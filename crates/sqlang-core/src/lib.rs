//! Language-agnostic SQL-lang engine: query parser, evaluator, file walker.
//! Language support lives in separate crates implementing [`Language`].

mod cache;
mod edit;
mod mutate;
mod eval;
mod explain;
mod group;
mod index;
mod join;
mod language;
mod meta;
mod node;
mod project;
mod query;
mod symbols;
mod walk;

use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use globset::{Glob, GlobSetBuilder};
use rayon::prelude::*;

pub use cache::{Cache, DEFAULT_LOCATION as DEFAULT_CACHE_LOCATION, Stats as CacheStats, Strategy as CacheStrategy};
pub use language::{KindDef, Language, Registry, attached_doc_span, starts_doc_comment};
pub use node::{Category, CodeNode, LineIndex, Value};
pub use join::Joined;
pub use project::{FIELDS, FieldPath, project, project_joined};
pub use edit::{FileChange, Plan, TextEdit};
pub use explain::{ScanStats, explain};
pub use walk::WalkMemo;
pub use index::{BuildStats as IndexBuildStats, DEFAULT_LOCATION as DEFAULT_INDEX_LOCATION, NameIndex};
pub use symbols::{ByteOccurrence, Document as SymbolDocument, Encoding as SymbolEncoding, Occurrence, SymbolIndex};
pub use mutate::plan;
pub use query::{AggFunc, Aggregate, BinOp, Dir, Expr, Grouping, Join, JoinKind, Position, Query, RenameTarget, SETTABLE, Statement, parse, parse_statement};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("SyntaxError: {0}")]
    Syntax(String),
    #[error("EvalError: {0}")]
    Eval(String),
    #[error("unknown entity '{0}'. Categories: call, function, type, variable, module, import, functionDefinition, *. Kinds: {1}")]
    UnknownEntity(String, String),
    #[error("unknown field '{0}'. Known: *, kind, category, lang, name, args, generics, text, path, file, line, column, endLine, endColumn, meta[.<key>], extra[.<key>]")]
    UnknownField(String),
    #[error("EditError: {0}")]
    Edit(String),
    #[error("bad glob '{0}': {1}")]
    Glob(String, String),
}

/// What a SELECT entity matches.
#[derive(Debug, Clone)]
pub(crate) enum Entity {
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
    /// Set for JOIN queries instead of `rows`.
    pub joined: Option<Joined>,
    /// Set for GROUP BY / aggregate queries: one object per group.
    pub grouped: Option<Vec<Value>>,
    /// Source files the query searched (matched FROM and have a backend).
    pub files_searched: usize,
    /// What a name query covered, stated so an agent does not re-check it
    /// (`None` when WHERE has no name / method equality).
    pub coverage: Option<String>,
}

impl Output {
    /// Rows reduced to the selected fields, ready to serialize.
    /// JOIN rows are objects keyed by alias: `{"c": {...}, "f": null}`.
    pub fn projected(&self) -> Vec<Value> {
        if let Some(g) = &self.grouped {
            return g.clone();
        }
        match &self.joined {
            Some(j) => j
                .tuples
                .iter()
                .map(|t| {
                    let nodes: Vec<Option<&CodeNode>> = t.iter().map(Option::as_ref).collect();
                    project_joined(self.fields.as_deref(), &j.aliases, &nodes)
                })
                .collect(),
            None => self.rows.iter().map(|n| project(self.fields.as_deref(), n)).collect(),
        }
    }

    /// Number of result rows (plain or joined).
    pub fn len(&self) -> usize {
        if let Some(g) = &self.grouped {
            return g.len();
        }
        self.joined.as_ref().map_or(self.rows.len(), |j| j.tuples.len())
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Files per parallel batch when LIMIT allows stopping early.
const CHUNK: usize = 256;

enum FileResult {
    Rows(Vec<CodeNode>),
    Warning(String),
    Error(Error),
}

/// A row's full source is needed only when a filter directly inspects it.
/// Dynamic keys and comparisons of the whole row conservatively count too.
pub(crate) fn needs_text(expr: &Expr, alias: &str, member_base: bool) -> bool {
    match expr {
        Expr::Literal(_) => false,
        Expr::Ident(name) => name == alias && !member_base,
        Expr::Member(obj, key) => {
            let key_needs_text = match key.as_ref() {
                Expr::Literal(Value::Str(name)) => name == "text",
                Expr::Literal(Value::Num(_)) => false,
                _ => true,
            };
            key_needs_text || needs_text(obj, alias, true) || needs_text(key, alias, false)
        }
        Expr::Not(inner) => needs_text(inner, alias, false),
        Expr::Binary(_, left, right) => {
            needs_text(left, alias, false) || needs_text(right, alias, false)
        }
    }
}

fn fill_text(node: &mut CodeNode, source: &str) -> Result<(), String> {
    if node.text.is_empty() && node.start < node.end {
        node.text = source
            .get(node.start..node.end)
            .ok_or_else(|| format!("invalid source range {}..{}", node.start, node.end))?
            .to_owned();
    }
    Ok(())
}

/// Fill `text` of rows left lazy, reading each file once.
pub(crate) fn fill_texts<'a>(nodes: impl Iterator<Item = &'a mut CodeNode>) {
    let mut sources: HashMap<PathBuf, Option<String>> = HashMap::new();
    for n in nodes {
        if n.text.is_empty() && n.start < n.end {
            let src = sources.entry(n.file.clone()).or_insert_with(|| std::fs::read_to_string(&n.file).ok());
            if let Some(src) = src {
                let _ = fill_text(n, src);
            }
        }
    }
}

fn fill_text_from_file(node: &mut CodeNode, source: &mut Option<String>, file: &Path) -> Result<(), String> {
    if node.text.is_empty() && node.start < node.end {
        if source.is_none() {
            *source = Some(std::fs::read_to_string(file).map_err(|e| e.to_string())?);
        }
        fill_text(node, source.as_deref().unwrap())?;
    }
    Ok(())
}

/// A whole WHERE clause of `alias.name = 'literal'` can be checked against
/// cached names before reconstructing rows. Other expressions keep full evaluation.
fn name_eq_hint<'a>(expr: &'a Expr, alias: &str) -> Option<&'a str> {
    let Expr::Binary(BinOp::Eq, left, right) = expr else { return None };
    let is_name = |e: &Expr| matches!(e,
        Expr::Member(obj, key)
            if matches!(obj.as_ref(), Expr::Ident(id) if id == alias)
            && matches!(key.as_ref(), Expr::Literal(Value::Str(k)) if k == "name")
    );
    match (left.as_ref(), right.as_ref()) {
        (a, Expr::Literal(Value::Str(value))) if is_name(a) => Some(value),
        (Expr::Literal(Value::Str(value)), a) if is_name(a) => Some(value),
        _ => None,
    }
}

/// Literal names a row must have, from a top-level `x.name = 'lit'` or
/// `x.name IN (...)` conjunct. `None` = no usable hint. Placeholders like
/// `<anonymous>` are synthetic (not in the source), so they disable it.
/// `x.extra.method = 'lit'`: the method segment is sliced from the source
/// too, so it can drive the prefilter and the name index like `name`.
fn method_eq_hint<'a>(expr: &'a Expr, alias: &str) -> Option<&'a str> {
    let Expr::Binary(BinOp::Eq, left, right) = expr else { return None };
    let is_method = |e: &Expr| {
        matches!(e, Expr::Member(obj, key)
            if matches!(key.as_ref(), Expr::Literal(Value::Str(k)) if k == "method")
            && matches!(obj.as_ref(), Expr::Member(o2, k2)
                if matches!(o2.as_ref(), Expr::Ident(id) if id == alias)
                && matches!(k2.as_ref(), Expr::Literal(Value::Str(k)) if k == "extra")))
    };
    match (left.as_ref(), right.as_ref()) {
        (a, Expr::Literal(Value::Str(v))) if is_method(a) => Some(v),
        (Expr::Literal(Value::Str(v)), a) if is_method(a) => Some(v),
        _ => None,
    }
}

/// Coverage of the top-level name / method filter, in words. Exact about
/// what was *not* searched, so the note is never an over-promise.
fn coverage_note(filter: &Expr, alias: &str, entity: &str, from: &[String]) -> Option<String> {
    // "every file" only when FROM did not narrow the search.
    let scope = if from == ["*"] { "every file and language".to_owned() } else { format!("files matching {}", from.join(", ")) };
    fn kinds(e: &Expr, alias: &str, name: &mut bool, method: &mut bool) -> bool {
        match e {
            Expr::Binary(BinOp::Or, l, r) => kinds(l, alias, name, method) && kinds(r, alias, name, method),
            e if name_eq_hint(e, alias).is_some() => {
                *name = true;
                true
            }
            e if method_eq_hint(e, alias).is_some() => {
                *method = true;
                true
            }
            _ => false,
        }
    }
    let calls = matches!(entity, "call" | "*" | "functionDefinition" | "functionDefenition");
    eval::conjuncts(filter).into_iter().find_map(|c| {
        let (mut name, mut method) = (false, false);
        kinds(c, alias, &mut name, &mut method).then_some(match (name, method, calls) {
            (true, true, _) => format!("complete: direct calls and member calls (a.b.name), {scope}"),
            (true, false, true) => format!(
                "exact `name` match; member calls a.b.name are NOT included (add OR {alias}.extra.method = '...')"
            ),
            (false, true, _) => format!("member calls by method name, {scope}"),
            _ => format!("exact name match, {scope}"),
        })
    })
}

pub(crate) fn name_needles(expr: &Expr, alias: &str) -> Option<Vec<String>> {
    fn one(e: &Expr, alias: &str, out: &mut Vec<String>) -> bool {
        match e {
            Expr::Binary(BinOp::Or, l, r) => one(l, alias, out) && one(r, alias, out),
            e => match name_eq_hint(e, alias).or_else(|| method_eq_hint(e, alias)) {
                Some(v) if !v.is_empty() && !v.starts_with('<') => {
                    out.push(v.to_owned());
                    true
                }
                _ => false,
            },
        }
    }
    eval::conjuncts(expr).into_iter().find_map(|c| {
        let mut out = Vec::new();
        one(c, alias, &mut out).then_some(out)
    })
}

/// Paths in warnings are relative to the working directory: absolute paths
/// cost agent context on every response.
fn rel(file: &Path, cwd: &Path) -> String {
    file.strip_prefix(cwd).unwrap_or(file).display().to_string()
}

fn scan_file(
    q: &Query,
    entity: &Entity,
    lang: &dyn Language,
    file: &Path,
    opts: &Options,
    candidates: Option<&std::collections::HashSet<u32>>,
) -> FileResult {
    let md = match std::fs::metadata(file) {
        Ok(md) => md,
        Err(e) => return FileResult::Warning(format!("{}: {e}", rel(file, opts.cwd))),
    };
    // Name index: an unchanged file without any wanted name is not even read.
    if let (Some(ix), Some(cand)) = (opts.index, candidates)
        && ix.can_skip(file.strip_prefix(opts.cwd).unwrap_or(file), &md, lang, cand)
    {
        if let Some(st) = opts.stats {
            ScanStats::add(&st.files_index_skipped, 1);
        }
        return FileResult::Rows(Vec::new());
    }
    let file_meta = meta::file_meta(file, opts.cwd, &md);
    let name_eq = q.filter.as_ref().and_then(|expr| name_eq_hint(expr, &q.alias));
    let cached = opts.cache.and_then(|cache| cache.lookup_metadata(lang, file, &md, name_eq));
    let mut source = None;
    let extracted = if let Some(nodes) = cached {
        if let Some(st) = opts.stats {
            ScanStats::add(&st.files_cached, 1);
        }
        Ok(nodes)
    } else {
        let read = match std::fs::read_to_string(file) {
            Ok(s) => s,
            Err(e) => return FileResult::Warning(format!("{}: {e}", rel(file, opts.cwd))),
        };
        // Prefilter: a file without any of the wanted names cannot match, so
        // skip parsing it. This is what keeps `name = '...'` queries fast on
        // big repos without an index.
        if lang.names_in_source()
            && let Some(needles) = q.filter.as_ref().and_then(|f| name_needles(f, &q.alias))
            && !needles.iter().any(|n| read.contains(n.as_str()))
        {
            if let Some(st) = opts.stats {
                ScanStats::add(&st.files_prefiltered, 1);
            }
            return FileResult::Rows(Vec::new());
        }
        if let Some(st) = opts.stats {
            ScanStats::add(&st.files_parsed, 1);
        }
        let nodes = match opts.cache {
            Some(cache) => cache.extract(lang, file, &md, &read),
            None => lang.extract_spans(file, &read),
        };
        source = Some(read);
        nodes
    };
    let nodes = match extracted {
        Ok(n) => n,
        Err(e) => return FileResult::Warning(format!("{}: {e}", rel(file, opts.cwd))),
    };
    // A file the index had to let through (new / changed) refreshes its entry.
    if let Some(ix) = opts.index {
        ix.record(file.strip_prefix(opts.cwd).unwrap_or(file), &md, lang, &nodes);
    }
    // SCIP: symbol at each byte offset where an occurrence starts.
    let mut symbol_at: HashMap<usize, (String, bool)> = HashMap::new();
    if let Some(doc) = opts.symbols.and_then(|ix| ix.document(Path::new(&rel(file, opts.cwd)))) {
        if source.is_none() {
            source = std::fs::read_to_string(file).ok();
        }
        if let Some(src) = &source {
            for o in doc.resolve(src) {
                // Definitions win when a reference shares the start offset.
                let e = symbol_at.entry(o.start).or_insert_with(|| (o.symbol.to_owned(), o.definition));
                if o.definition && !e.1 {
                    *e = (o.symbol.to_owned(), true);
                }
            }
        }
    }
    let mut rows = Vec::new();
    let filter_needs_text = q.filter.as_ref().is_some_and(|expr| needs_text(expr, &q.alias, false));
    if let Some(st) = opts.stats {
        ScanStats::add(&st.rows_extracted, nodes.len());
    }
    for mut node in nodes {
        if !entity.matches(&node) {
            continue;
        }
        if let Some(st) = opts.stats {
            ScanStats::add(&st.rows_entity, 1);
        }
        node.meta = file_meta.clone();
        if let Some((sym, def)) = symbol_at.get(&node.name_span.map_or(node.start, |s| s.0)) {
            node.extra.insert("symbol".into(), Value::Str(sym.clone()));
            node.extra.insert("definition".into(), Value::Bool(*def));
        }
        if let Some(filter) = &q.filter {
            if filter_needs_text && let Err(e) = fill_text_from_file(&mut node, &mut source, file) {
                return FileResult::Warning(format!("{}: {e}", rel(file, opts.cwd)));
            }
            let row = node.to_value();
            match eval::eval(filter, &eval::Scope { bindings: &[(q.alias.as_str(), &row)] }) {
                Ok(v) if v.truthy() => {}
                Ok(_) => continue,
                Err(e) => return FileResult::Error(e),
            }
        }
        if !opts.lazy_text
            && let Err(e) = fill_text_from_file(&mut node, &mut source, file)
        {
            return FileResult::Warning(format!("{}: {e}", rel(file, opts.cwd)));
        }
        if let Some(st) = opts.stats {
            ScanStats::add(&st.rows_where, 1);
        }
        rows.push(node);
        // Per-file cap: rows beyond LIMIT can never be returned.
        if q.order_by.is_none() && q.limit.is_some_and(|l| rows.len() >= l) {
            break;
        }
    }
    FileResult::Rows(rows)
}

/// Where and how to run a query.
#[derive(Debug, Clone, Copy)]
pub struct Options<'a> {
    pub cwd: &'a Path,
    /// Reuse rows of unchanged files. The caller decides when to `save` it.
    pub cache: Option<&'a Cache>,
    /// Semantic index (SCIP): rows get `extra.symbol` / `extra.definition`,
    /// and `RENAME` can rewrite every occurrence of a symbol.
    pub symbols: Option<&'a SymbolIndex>,
    /// Counters for `EXPLAIN ANALYZE`; `None` costs nothing.
    pub stats: Option<&'a ScanStats>,
    /// Shared directory listings, so JOIN sides walk the tree once.
    pub walked: Option<&'a WalkMemo>,
    /// Persistent name index: name queries skip unchanged files without reading them.
    pub index: Option<&'a NameIndex>,
    /// Leave `text` empty on returned rows (the caller fills it for the rows
    /// it keeps). JOIN sides use this: most side rows never reach the output.
    pub lazy_text: bool,
}

impl<'a> Options<'a> {
    pub fn new(cwd: &'a Path) -> Self {
        Options { cwd, cache: None, symbols: None, stats: None, walked: None, index: None, lazy_text: false }
    }

    pub fn index(mut self, index: &'a NameIndex) -> Self {
        self.index = Some(index);
        self
    }

    pub fn symbols(mut self, index: &'a SymbolIndex) -> Self {
        self.symbols = Some(index);
        self
    }

    pub fn cache(mut self, cache: &'a Cache) -> Self {
        self.cache = Some(cache);
        self
    }
}

pub fn execute(src: &str, registry: &Registry, cwd: &Path) -> Result<Output, Error> {
    run(&parse(src)?, registry, &Options::new(cwd))
}

pub fn execute_with(src: &str, registry: &Registry, opts: &Options) -> Result<Output, Error> {
    run(&parse(src)?, registry, opts)
}

pub fn run(q: &Query, registry: &Registry, opts: &Options) -> Result<Output, Error> {
    if q.group.is_some() {
        return group::run_grouped(q, registry, opts);
    }
    if !q.joins.is_empty() {
        return join::run_join(q, registry, opts);
    }
    let cwd = opts.cwd;
    let entity = Entity::resolve(&q.entity, registry)?;

    // Pattern without '/' matches by file name anywhere (like `*.test.ts`).
    let mut builder = GlobSetBuilder::new();
    for pat in &q.from {
        let full = if pat.contains('/') { pat.clone() } else { format!("**/{pat}") };
        builder.add(Glob::new(&full).map_err(|e| Error::Glob(pat.clone(), e.to_string()))?);
    }
    let globs = builder.build().map_err(|e| Error::Glob(q.from.join(", "), e.to_string()))?;

    let t_walk = std::time::Instant::now();
    let (walked, n_walked) = walk::files(cwd, &q.from, opts.walked);
    let mut files: Vec<_> = walked.into_iter().filter(|p| p.strip_prefix(cwd).is_ok_and(|rel| globs.is_match(rel))).collect();
    files.sort();
    if let Some(st) = opts.stats {
        ScanStats::add(&st.files_walked, n_walked);
        ScanStats::add(&st.files_matched, files.len());
        ScanStats::add(&st.files_with_backend, files.iter().filter(|f| registry.for_path(f).is_some()).count());
        ScanStats::time(&st.walk_ns, t_walk);
    }
    let t_scan = std::time::Instant::now();
    let candidates = opts
        .index
        .and_then(|ix| q.filter.as_ref().and_then(|f| name_needles(f, &q.alias)).map(|n| ix.candidates(&n)));

    let mut out = Output { fields: q.fields.clone(), ..Output::default() };
    out.files_searched = files.iter().filter(|f| registry.for_path(f).is_some()).count();
    out.coverage = q.filter.as_ref().and_then(|f| coverage_note(f, &q.alias, &q.entity, &q.from));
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
            .filter_map(|file| registry.for_path(file).map(|lang| scan_file(q, &entity, lang, file, opts, candidates.as_ref())))
            .collect();
        for res in results {
            match res {
                FileResult::Rows(rows) => out.rows.extend(rows),
                FileResult::Warning(w) => {
                    if let Some(st) = opts.stats {
                        ScanStats::add(&st.files_warned, 1);
                    }
                    out.warnings.push(w)
                }
                FileResult::Error(e) => return Err(e),
            }
        }
        if q.order_by.is_none() && q.limit.is_some_and(|l| out.rows.len() >= l) {
            if let Some(st) = opts.stats
                && files.len() > chunk
            {
                st.early_stop.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            break;
        }
    }
    if let Some(st) = opts.stats {
        ScanStats::time(&st.scan_ns, t_scan);
    }
    let t_sort = std::time::Instant::now();

    if let Some((expr, dir)) = &q.order_by {
        let mut keyed = out
            .rows
            .drain(..)
            .map(|n| {
                let row = n.to_value();
                Ok((eval::eval(expr, &eval::Scope { bindings: &[(q.alias.as_str(), &row)] })?, n))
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
    if let Some(st) = opts.stats {
        ScanStats::time(&st.sort_ns, t_sort);
    }
    Ok(out)
}
