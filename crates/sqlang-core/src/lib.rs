//! Language-agnostic SQL-lang engine: query parser, evaluator, file walker.
//! Language support lives in separate crates implementing [`Language`].

mod eval;
mod language;
mod meta;
mod node;
mod project;
mod query;

use std::cmp::Ordering;
use std::path::Path;

use globset::{Glob, GlobSetBuilder};
use ignore::WalkBuilder;
use rayon::prelude::*;

pub use language::{KindDef, Language, Registry};
pub use node::{Category, CodeNode, LineIndex, Value};
pub use project::{FIELDS, FieldPath, project};
pub use query::{BinOp, Dir, Expr, Query, parse};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("SyntaxError: {0}")]
    Syntax(String),
    #[error("EvalError: {0}")]
    Eval(String),
    #[error("unknown entity '{0}'. Categories: call, function, type, variable, module, functionDefinition, *. Kinds: {1}")]
    UnknownEntity(String, String),
    #[error("unknown field '{0}'. Known: *, kind, category, lang, name, args, generics, text, path, file, line, column, endLine, endColumn, meta[.<key>], extra[.<key>]")]
    UnknownField(String),
    #[error("bad glob '{0}': {1}")]
    Glob(String, String),
}

/// What a SELECT entity matches.
#[derive(Debug, Clone)]
enum Entity {
    /// Portable categories: `type`, `function`, `functionDefinition`, `*`.
    Categories(Vec<Category>),
    /// One language-specific kind: `struct`, `interface`, `method`.
    Kind(String),
}

impl Entity {
    /// Categories win over kinds with the same name (`function` = every
    /// callable definition, including methods and arrows).
    fn resolve(name: &str, registry: &Registry) -> Result<Entity, Error> {
        use Category::*;
        let cats = match name {
            "*" => Category::ALL.to_vec(),
            // `functionDefenition` kept as alias for the spelling in the original spec.
            "functionDefinition" | "functionDefenition" => vec![Call, Function],
            _ => match Category::parse(name) {
                Some(c) => vec![c],
                None if registry.kind_names().contains(&name) => return Ok(Entity::Kind(name.to_owned())),
                None => return Err(Error::UnknownEntity(name.to_owned(), registry.kind_names().join(", "))),
            },
        };
        Ok(Entity::Categories(cats))
    }

    fn matches(&self, node: &CodeNode) -> bool {
        match self {
            Entity::Categories(c) => c.contains(&node.category),
            Entity::Kind(k) => node.kind == k,
        }
    }
}

/// Result of a run: matched rows plus non-fatal per-file parse errors.
#[derive(Debug, Default)]
pub struct Output {
    pub rows: Vec<CodeNode>,
    pub warnings: Vec<String>,
    /// Field list from the query; `None` = default fields (no `meta`).
    pub fields: Option<Vec<FieldPath>>,
}

impl Output {
    /// Rows reduced to the selected fields, ready to serialize.
    pub fn projected(&self) -> Vec<Value> {
        self.rows.iter().map(|n| project(self.fields.as_deref(), n)).collect()
    }
}

/// Files per parallel batch when LIMIT allows stopping early.
const CHUNK: usize = 256;

enum FileResult {
    Rows(Vec<CodeNode>),
    Warning(String),
    Error(Error),
}

fn scan_file(q: &Query, entity: &Entity, lang: &dyn Language, file: &Path, cwd: &Path) -> FileResult {
    let file_meta = match std::fs::metadata(file) {
        Ok(md) => meta::file_meta(file, cwd, &md),
        Err(e) => return FileResult::Warning(format!("{}: {e}", file.display())),
    };
    let source = match std::fs::read_to_string(file) {
        Ok(s) => s,
        Err(e) => return FileResult::Warning(format!("{}: {e}", file.display())),
    };
    let nodes = match lang.extract(file, &source) {
        Ok(n) => n,
        Err(e) => return FileResult::Warning(format!("{}: {e}", file.display())),
    };
    let mut rows = Vec::new();
    for mut node in nodes {
        if !entity.matches(&node) {
            continue;
        }
        node.meta = file_meta.clone();
        if let Some(filter) = &q.filter {
            let row = node.to_value();
            match eval::eval(filter, &eval::Scope { alias: &q.alias, row: &row }) {
                Ok(v) if v.truthy() => {}
                Ok(_) => continue,
                Err(e) => return FileResult::Error(e),
            }
        }
        rows.push(node);
        // Per-file cap: rows beyond LIMIT can never be returned.
        if q.order_by.is_none() && q.limit.is_some_and(|l| rows.len() >= l) {
            break;
        }
    }
    FileResult::Rows(rows)
}

pub fn execute(src: &str, registry: &Registry, cwd: &Path) -> Result<Output, Error> {
    run(&parse(src)?, registry, cwd)
}

pub fn run(q: &Query, registry: &Registry, cwd: &Path) -> Result<Output, Error> {
    let entity = Entity::resolve(&q.entity, registry)?;

    // Pattern without '/' matches by file name anywhere (like `*.test.ts`).
    let mut builder = GlobSetBuilder::new();
    for pat in &q.from {
        let full = if pat.contains('/') { pat.clone() } else { format!("**/{pat}") };
        builder.add(Glob::new(&full).map_err(|e| Error::Glob(pat.clone(), e.to_string()))?);
    }
    let globs = builder.build().map_err(|e| Error::Glob(q.from.join(", "), e.to_string()))?;

    let mut files: Vec<_> = WalkBuilder::new(cwd)
        .build()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
        .map(|e| e.into_path())
        .filter(|p| p.strip_prefix(cwd).is_ok_and(|rel| globs.is_match(rel)))
        .collect();
    files.sort();

    let mut out = Output { fields: q.fields.clone(), ..Output::default() };
    // Without ORDER BY a LIMIT can stop early, so files go in bounded chunks;
    // otherwise everything is parsed in one parallel pass.
    let chunk = match (q.limit, &q.order_by) {
        (Some(_), None) => CHUNK,
        _ => files.len().max(1),
    };
    for batch in files.chunks(chunk) {
        // `collect` on an indexed parallel iterator keeps file order.
        let results: Vec<FileResult> = batch
            .par_iter()
            .filter_map(|file| registry.for_path(file).map(|lang| scan_file(q, &entity, lang, file, cwd)))
            .collect();
        for res in results {
            match res {
                FileResult::Rows(rows) => out.rows.extend(rows),
                FileResult::Warning(w) => out.warnings.push(w),
                FileResult::Error(e) => return Err(e),
            }
        }
        if q.order_by.is_none() && q.limit.is_some_and(|l| out.rows.len() >= l) {
            break;
        }
    }

    if let Some((expr, dir)) = &q.order_by {
        let mut keyed = out
            .rows
            .drain(..)
            .map(|n| {
                let row = n.to_value();
                Ok((eval::eval(expr, &eval::Scope { alias: &q.alias, row: &row })?, n))
            })
            .collect::<Result<Vec<_>, Error>>()?;
        keyed.sort_by(|(a, _), (b, _)| {
            let o = a.compare(b).unwrap_or(Ordering::Equal);
            if *dir == Dir::Desc { o.reverse() } else { o }
        });
        out.rows = keyed.into_iter().map(|(_, n)| n).collect();
    }
    if let Some(l) = q.limit {
        out.rows.truncate(l);
    }
    Ok(out)
}
