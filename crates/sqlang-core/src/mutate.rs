//! UPDATE / DELETE / INSERT / UPSERT → [`Plan`] (dry run). See `edit.rs` for
//! the safety checks every plan goes through before it can be applied.

use std::path::{Path, PathBuf};

use crate::edit::{Builder, Overlap, Plan, TextEdit};
use crate::eval::{self, Scope};
use crate::query::{Expr, Position, Query, Statement};
use crate::{Category, CodeNode, Entity, Error, Options, Registry, Value};

fn loc(n: &CodeNode, cwd: &Path) -> String {
    let rel = n.file.strip_prefix(cwd).unwrap_or(&n.file);
    format!("{}:{}:{}", rel.display(), n.line, n.column)
}

/// A file named in a statement (`INSERT INTO '<file>'`): relative to cwd,
/// no `..`. Absolute paths are refused even when they point inside cwd, so a
/// statement means the same thing wherever it runs. `edit::confine` then
/// resolves symlinks and checks the real location.
fn user_path(cwd: &Path, file: &str) -> Result<PathBuf, Error> {
    let p = Path::new(file);
    if p.is_absolute() || p.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return Err(Error::Edit(format!("{file}: use a path relative to the working directory, without '..'")));
    }
    Ok(cwd.join(p))
}

/// Byte range of an import's alias (`extra.local`) inside the row: the first
/// whole-word occurrence that does not overlap the imported name. Works for
/// every backend's syntax (`a as b`, `b "path"`, `B = A.B`) without a span field.
fn local_span(n: &CodeNode, src: &str) -> Option<(usize, usize)> {
    let Some(Value::Str(local)) = n.extra.get("local") else { return None };
    let body = src.get(n.start..n.end)?;
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let mut from = 0;
    while let Some(i) = body[from..].find(local.as_str()) {
        let (s, e) = (n.start + from + i, n.start + from + i + local.len());
        let before = src[..s].chars().next_back();
        let after = src[e..].chars().next();
        let whole = before.is_none_or(|c| !is_word(c)) && after.is_none_or(|c| !is_word(c));
        let in_name = n.name_span.is_some_and(|(ns, ne)| s < ne && ns < e);
        if whole && !in_name {
            return Some((s, e));
        }
        from += i + local.len().max(1);
    }
    None
}

fn read(path: &Path) -> Result<String, Error> {
    std::fs::read_to_string(path).map_err(|e| Error::Edit(format!("{}: {e}", path.display())))
}

fn as_text(v: Value, what: &str) -> Result<String, Error> {
    match v {
        Value::Str(s) => Ok(s),
        Value::Num(n) => Ok(n.to_string()),
        Value::Bool(b) => Ok(b.to_string()),
        other => Err(Error::Edit(format!("SET {what}: expected a string, got {other:?}"))),
    }
}

/// Byte range of the line(s) `start..end` sits on, if nothing else shares
/// them; otherwise `start..end` itself. Also swallows one blank line when the
/// removal would leave two in a row.
fn removal_range(src: &str, start: usize, end: usize) -> (usize, usize) {
    let line_start = src[..start].rfind('\n').map_or(0, |i| i + 1);
    let line_end = src[end..].find('\n').map_or(src.len(), |i| end + i + 1);
    let before_blank = src[line_start..start].trim().is_empty();
    let after_blank = src[end..line_end].trim().is_empty();
    if !(before_blank && after_blank) {
        return (start, end);
    }
    let prev_blank = line_start == 0 || {
        let prev_start = src[..line_start - 1].rfind('\n').map_or(0, |i| i + 1);
        src[prev_start..line_start].trim().is_empty()
    };
    let next_end = src[line_end..].find('\n').map_or(src.len(), |i| line_end + i + 1);
    let next_blank = line_end < src.len() && src[line_end..next_end].trim().is_empty();
    if prev_blank && next_blank { (line_start, next_end) } else { (line_start, line_end) }
}

fn indent_of(src: &str, at: usize) -> &str {
    let line_start = src[..at].rfind('\n').map_or(0, |i| i + 1);
    let line = &src[line_start..];
    &line[..line.len() - line.trim_start().len()]
}

fn indent(code: &str, ind: &str) -> String {
    code.lines()
        .map(|l| if l.is_empty() { String::new() } else { format!("{ind}{l}") })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Rows of a target query (all fields, `text` filled).
fn target_rows(q: &Query, registry: &Registry, opts: &Options) -> Result<(Vec<CodeNode>, Vec<String>), Error> {
    let out = crate::run(q, registry, opts)?;
    Ok((out.rows, out.warnings))
}

fn plan_update(target: &Query, sets: &[(String, Expr)], registry: &Registry, opts: &Options) -> Result<Plan, Error> {
    let (rows, warnings) = target_rows(target, registry, opts)?;
    let mut b = Builder::default();
    let mut sources: std::collections::HashMap<PathBuf, String> = Default::default();
    for n in &rows {
        let src = match sources.get(&n.file) {
            Some(s) => s.clone(),
            None => {
                let s = read(&n.file)?;
                sources.insert(n.file.clone(), s.clone());
                s
            }
        };
        let row = n.to_value();
        for (field, expr) in sets {
            let v = eval::eval(expr, &Scope { bindings: &[(target.alias.as_str(), &row)] })?;
            let text = as_text(v, field)?;
            let (start, end) = match field.as_str() {
                "name" => n.name_span.ok_or_else(|| {
                    Error::Edit(format!("{}: {} '{}' has no renameable name", loc(n, opts.cwd), n.kind, n.name))
                })?,
                "local" => local_span(n, &src).ok_or_else(|| {
                    Error::Edit(format!("{}: {} '{}' has no alias (extra.local) to rename", loc(n, opts.cwd), n.kind, n.name))
                })?,
                _ => (n.start, n.end),
            };
            b.add(&n.file, Some(&src), TextEdit { start, end, text });
        }
    }
    let mut plan = b.build(registry, opts.cwd, Overlap::Reject)?;
    plan.warnings.splice(0..0, warnings);
    Ok(plan)
}

fn plan_delete(target: &Query, registry: &Registry, opts: &Options) -> Result<Plan, Error> {
    let (rows, warnings) = target_rows(target, registry, opts)?;
    let mut b = Builder::default();
    let mut sources: std::collections::HashMap<PathBuf, String> = Default::default();
    for n in &rows {
        let (s, e) = n.stmt_span.ok_or_else(|| {
            Error::Edit(format!(
                "{}: {} '{}' is not a standalone statement (an argument, or one of several declarators); \
                 delete the enclosing node instead",
                loc(n, opts.cwd),
                n.kind,
                n.name
            ))
        })?;
        let src = match sources.get(&n.file) {
            Some(s) => s.clone(),
            None => {
                let s = read(&n.file)?;
                sources.insert(n.file.clone(), s.clone());
                s
            }
        };
        let (start, end) = removal_range(&src, s, e);
        b.add(&n.file, Some(&src), TextEdit { start, end, text: String::new() });
    }
    let mut plan = b.build(registry, opts.cwd, Overlap::DropContained)?;
    plan.warnings.splice(0..0, warnings);
    Ok(plan)
}

/// The single node an INSERT anchor matches, in exactly `file`.
fn anchor(q: &Query, file: &Path, registry: &Registry, opts: &Options) -> Result<CodeNode, Error> {
    let (rows, _) = target_rows(q, registry, opts)?;
    let mut rows: Vec<_> = rows.into_iter().filter(|n| n.file == file).collect();
    match rows.len() {
        1 => Ok(rows.remove(0)),
        0 => Err(Error::Edit(format!("anchor not found in {}: no {} matches", file.display(), q.entity))),
        n => Err(Error::Edit(format!(
            "anchor is ambiguous in {}: {n} {} rows match ({}); add WHERE conditions",
            file.display(),
            q.entity,
            rows.iter().take(3).map(|r| loc(r, opts.cwd)).collect::<Vec<_>>().join(", ")
        ))),
    }
}

fn plan_insert(file: &str, position: &Position, values: &[String], registry: &Registry, opts: &Options) -> Result<Plan, Error> {
    let path = user_path(opts.cwd, file)?;
    let before = std::fs::read_to_string(&path).ok();
    let src = before.as_deref().unwrap_or("");
    let code = values.join("\n");
    let edit = match position {
        Position::End => {
            let mut text = String::new();
            if !src.is_empty() {
                if !src.ends_with('\n') {
                    text.push('\n');
                }
                text.push('\n');
            }
            text.push_str(&code);
            text.push('\n');
            TextEdit { start: src.len(), end: src.len(), text }
        }
        Position::Start => {
            let sep = if src.is_empty() { "\n" } else { "\n\n" };
            TextEdit { start: 0, end: 0, text: format!("{code}{sep}") }
        }
        Position::Before(q) | Position::After(q) => {
            if before.is_none() {
                return Err(Error::Edit(format!("{file}: does not exist; BEFORE / AFTER need an existing file")));
            }
            let a = anchor(q, &path, registry, opts)?;
            let (s, e) = a.stmt_span.unwrap_or((a.start, a.end));
            let ind = indent_of(src, s);
            // Definitions get a blank line between them; statements do not.
            let gap = if matches!(a.category, Category::Function | Category::Type | Category::Module) { "\n" } else { "" };
            if matches!(position, Position::After(_)) {
                let at = src[e..].find('\n').map_or(src.len(), |i| e + i);
                TextEdit { start: at, end: at, text: format!("\n{gap}{}", indent(&code, ind)) }
            } else {
                let at = src[..s].rfind('\n').map_or(0, |i| i + 1);
                TextEdit { start: at, end: at, text: format!("{}\n{gap}", indent(&code, ind)) }
            }
        }
    };
    let mut b = Builder::default();
    b.add(&path, before.as_deref(), edit);
    b.build(registry, opts.cwd, Overlap::Reject)
}

fn plan_upsert(entity: &str, file: &str, values: &[String], registry: &Registry, opts: &Options) -> Result<Plan, Error> {
    let path = user_path(opts.cwd, file)?;
    let lang = registry
        .for_path(&path)
        .ok_or_else(|| Error::Edit(format!("{file}: no language backend for this extension")))?;
    let entity = Entity::resolve(entity, registry)?;
    let before = std::fs::read_to_string(&path).ok();
    let src = before.clone().unwrap_or_default();
    let existing = match &before {
        Some(s) => lang.extract(&path, s).map_err(|e| Error::Edit(format!("{file}: {e}")))?,
        None => Vec::new(),
    };

    let mut b = Builder::default();
    let mut appended = Vec::new();
    for value in values {
        let snippet = lang.extract(&path, value).map_err(|e| Error::Edit(format!("UPSERT value: {e}")))?;
        let key = snippet
            .iter()
            .find(|n| entity.matches(n) && n.name != "<anonymous>")
            .ok_or_else(|| Error::Edit(format!("UPSERT value has no named {} to match on: {value}", entity_name(&entity))))?;
        let matches: Vec<_> = existing.iter().filter(|n| n.kind == key.kind && n.name == key.name).collect();
        match matches.as_slice() {
            [] => appended.push(value.trim().to_owned()),
            [n] => {
                let (s, e) = n.stmt_span.unwrap_or((n.start, n.end));
                b.add(&path, before.as_deref(), TextEdit { start: s, end: e, text: value.trim().to_owned() });
            }
            many => {
                return Err(Error::Edit(format!(
                    "UPSERT {} '{}': {} matches in {file}; cannot pick one",
                    key.kind,
                    key.name,
                    many.len()
                )));
            }
        }
    }
    if !appended.is_empty() {
        let mut text = String::new();
        if !src.is_empty() {
            if !src.ends_with('\n') {
                text.push('\n');
            }
            text.push('\n');
        }
        text.push_str(&appended.join("\n\n"));
        text.push('\n');
        b.add(&path, before.as_deref(), TextEdit { start: src.len(), end: src.len(), text });
    }
    b.build(registry, opts.cwd, Overlap::Reject)
}

fn entity_name(e: &Entity) -> String {
    match e {
        Entity::Kind(k) => k.clone(),
        Entity::Categories(c) => c.iter().map(|c| c.as_str()).collect::<Vec<_>>().join("/"),
    }
}

/// Dry run of a write statement. `SELECT` is rejected: use `execute`.
pub fn plan(statement: &Statement, registry: &Registry, opts: &Options) -> Result<Plan, Error> {
    match statement {
        Statement::Select(_) => Err(Error::Edit("SELECT does not change files; use a query instead".into())),
        Statement::Update { target, sets } => plan_update(target, sets, registry, opts),
        Statement::Delete { target } => plan_delete(target, registry, opts),
        Statement::Insert { file, position, values } => plan_insert(file, position, values, registry, opts),
        Statement::Upsert { entity, file, values } => plan_upsert(entity, file, values, registry, opts),
    }
}
