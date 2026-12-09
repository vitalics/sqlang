//! UPDATE / DELETE / INSERT / UPSERT → [`Plan`] (dry run). See `edit.rs` for
//! the safety checks every plan goes through before it can be applied.

use std::path::{Path, PathBuf};

use crate::edit::{Builder, Overlap, Plan, TextEdit};
use crate::eval::{self, Scope};
use crate::query::{Expr, Position, Query, RenameTarget, Statement};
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

/// Byte range of argument / parameter `i` of a row, found in its text: the
/// first `(` after the name, split at top-level commas (nesting and string
/// literals respected). Refuses unless the piece count equals what the
/// backend reported in `args` (catches trailing lambdas, macro syntax, ...).
fn arg_span(n: &CodeNode, src: &str, i: usize) -> Result<(usize, usize), String> {
    let from = n.name_span.map_or(n.start, |(_, e)| if e >= n.start && e <= n.end { e } else { n.start });
    let body = src.get(from..n.end).ok_or("node outside the file")?;
    let open = body.find('(').ok_or("no argument list in the source")? + from;
    let bytes = src.as_bytes();
    let mut pieces: Vec<(usize, usize)> = Vec::new();
    let (mut depth, mut start, mut k) = (0i32, open + 1, open);
    let mut quote: Option<u8> = None;
    while k < n.end {
        let c = bytes[k];
        match quote {
            Some(q) => {
                if c == b'\\' {
                    k += 1;
                } else if c == q {
                    quote = None;
                }
            }
            None => match c {
                b'"' | b'`' => quote = Some(c),
                // Rust: `'x'` / `'\\n'` are chars, `'a` is a lifetime; elsewhere `'` opens a string.
                b'\'' if n.lang != "rust" || src[k + 1..].find('\'').is_some_and(|j| j <= 3) => quote = Some(c),
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        pieces.push((start, k));
                        break;
                    }
                }
                b',' if depth == 1 => {
                    pieces.push((start, k));
                    start = k + 1;
                }
                _ => {}
            },
        }
        k += 1;
    }
    // Trim whitespace; drop the empty piece of `()` or a trailing comma.
    let trimmed: Vec<(usize, usize)> = pieces
        .into_iter()
        .map(|(s, e)| {
            let t = &src[s..e];
            let lead = t.len() - t.trim_start().len();
            (s + lead, s + lead + t.trim().len())
        })
        .filter(|(s, e)| s < e)
        .collect();
    // Kotlin / Swift style trailing lambdas live after `)`: the arguments in
    // parentheses are still safe to edit, the lambda itself is not.
    let trailing = n.args.len() > trimmed.len() && n.args[trimmed.len()..].iter().all(|a| *a == Value::from("<fn>"));
    if trailing && i >= trimmed.len() {
        return Err(format!("args[{i}] is a trailing lambda outside the parentheses; use SET text"));
    }
    if trimmed.len() != n.args.len() && !trailing {
        return Err(format!(
            "cannot locate args[{i}] safely: the source has {} argument(s) in parentheses, the row has {}; use SET text",
            trimmed.len(),
            n.args.len()
        ));
    }
    trimmed.get(i).copied().ok_or_else(|| format!("args[{i}] does not exist ({} argument(s))", n.args.len()))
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
    if rows.is_empty() {
        return Err(Error::Edit("0 rows matched".into()));
    }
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
                f if f.starts_with("args[") => {
                    let i: usize = f[5..f.len() - 1].parse().unwrap_or(usize::MAX);
                    arg_span(n, &src, i).map_err(|why| Error::Edit(format!("{}: {} '{}': {why}", loc(n, opts.cwd), n.kind, n.name)))?
                }
                "text" if n.kind == "import" && n.lang == "js" => {
                    let count = n.extra.get("specifiers").and_then(|v| match v {
                        Value::Num(n) => Some(*n as usize),
                        _ => None,
                    }).unwrap_or(1);
                    if count != 1 {
                        return Err(Error::Edit(format!(
                            "{}: import has {count} specifiers; use SET x.name or edit the declaration",
                            loc(n, opts.cwd)
                        )));
                    }
                    let (start, end) = n.stmt_span.unwrap_or((n.start, n.end));
                    let start = registry.for_path(&n.file)
                        .filter(|lang| lang.starts_with_doc_comment(&text))
                        .and_then(|lang| lang.leading_doc_span(&src, start))
                        .unwrap_or(start);
                    (start, end)
                }
                "text" if n.kind != "import" => {
                    let (start, end) = n.stmt_span.unwrap_or((n.start, n.end));
                    let start = registry.for_path(&n.file)
                        .filter(|lang| lang.starts_with_doc_comment(&text))
                        .and_then(|lang| lang.leading_doc_span(&src, start))
                        .unwrap_or(start);
                    (start, end)
                }
                _ => (n.start, n.end),
            };
            b.add(&n.file, Some(&src), TextEdit { start, end, text });
        }
    }
    let mut plan = b.build(registry, opts.cwd, Overlap::Reject)?;
    plan.warnings.splice(0..0, warnings);
    plan.matched = rows.len();
    Ok(plan)
}

fn plan_delete(target: &Query, registry: &Registry, opts: &Options) -> Result<Plan, Error> {
    let (rows, warnings) = target_rows(target, registry, opts)?;
    if rows.is_empty() {
        return Err(Error::Edit("0 rows matched".into()));
    }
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
    plan.matched = rows.len();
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
    let mut matched = 0;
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
                matched += 1;
                let (s, e) = n.stmt_span.unwrap_or((n.start, n.end));
                let s = if lang.starts_with_doc_comment(value) {
                    lang.leading_doc_span(&src, s).unwrap_or(s)
                } else {
                    s
                };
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
    let mut plan = b.build(registry, opts.cwd, Overlap::Reject)?;
    plan.matched = matched;
    Ok(plan)
}

fn entity_name(e: &Entity) -> String {
    match e {
        Entity::Kind(k) => k.clone(),
        Entity::Categories(c) => c.iter().map(|c| c.as_str()).collect::<Vec<_>>().join("/"),
    }
}

/// RENAME via the semantic index: every occurrence of one symbol, in every
/// file the index knows, including references that are not rows (a function
/// passed as a value, a type in a signature). Refuses when the index is stale.
fn plan_rename(target: &RenameTarget, to: &str, registry: &Registry, opts: &Options) -> Result<Plan, Error> {
    let index = opts
        .symbols
        .ok_or_else(|| Error::Edit("RENAME needs a semantic index: pass --scip <index.scip>".into()))?;
    let mut matched = 0;
    // (symbol, document for file-local symbols)
    let (symbol, local_doc): (String, Option<PathBuf>) = match target {
        RenameTarget::Symbol(s) => (s.clone(), None),
        RenameTarget::Query(q) => {
            let (rows, _) = target_rows(q, registry, opts)?;
            if rows.is_empty() {
                return Err(Error::Edit("0 rows matched".into()));
            }
            matched = rows.len();
            let mut found: Vec<(String, Option<PathBuf>)> = Vec::new();
            for r in &rows {
                if let Some(Value::Str(sym)) = r.extra.get("symbol") {
                    let doc = crate::symbols::is_local(sym)
                        .then(|| r.file.strip_prefix(opts.cwd).unwrap_or(&r.file).to_path_buf());
                    if !found.iter().any(|(s, d)| s == sym && *d == doc) {
                        found.push((sym.clone(), doc));
                    }
                }
            }
            match found.len() {
                1 => found.remove(0),
                0 => {
                    return Err(Error::Edit(format!(
                        "RENAME: {} row(s) matched, none has a symbol in the index; the index is out of date or does not cover these files, re-run the indexer",
                        rows.len()
                    )));
                }
                n => {
                    let list: Vec<_> = found.iter().take(5).map(|(s, _)| s.as_str()).collect();
                    return Err(Error::Edit(format!(
                        "RENAME: matched rows belong to {n} different symbols; narrow the WHERE: {}",
                        list.join(", ")
                    )));
                }
            }
        }
    };
    let docs: Vec<PathBuf> = match &local_doc {
        Some(d) => vec![d.clone()],
        None => index.documents_with(&symbol).cloned().collect(),
    };
    if docs.is_empty() {
        return Err(Error::Edit(format!("RENAME: symbol '{symbol}' does not occur in the index")));
    }
    let mut b = Builder::default();
    let mut old: Option<String> = None;
    for rel in docs {
        let path = opts.cwd.join(&rel);
        let src = read(&path).map_err(|_| {
            Error::Edit(format!("{}: in the index but not on disk; the index is out of date, re-run the indexer", rel.display()))
        })?;
        let doc = index.document(&rel).expect("listed by documents_with");
        let occ: Vec<_> = doc.occurrences.iter().filter(|o| o.symbol == symbol).collect();
        let resolved: Vec<_> = doc.resolve(&src).into_iter().filter(|o| o.symbol == symbol).collect();
        if resolved.len() != occ.len() {
            return Err(Error::Edit(format!("{}: the index is out of date (its positions do not fit the file); re-run the indexer", rel.display())));
        }
        for o in resolved {
            let text = &src[o.start..o.end];
            let expected = old.get_or_insert_with(|| text.to_owned());
            if text != expected {
                let line = src[..o.start].matches('\n').count() + 1;
                return Err(Error::Edit(format!(
                    "{}:{line}: index says '{expected}' is here but the file has '{text}'; the index is out of date, re-run the indexer",
                    rel.display()
                )));
            }
            b.add(&path, Some(&src), TextEdit { start: o.start, end: o.end, text: to.to_owned() });
        }
    }
    let mut plan = b.build(registry, opts.cwd, Overlap::Reject)?;
    plan.matched = matched;
    Ok(plan)
}

/// Dry run of a write statement. `SELECT` is rejected: use `execute`.
pub fn plan(statement: &Statement, registry: &Registry, opts: &Options) -> Result<Plan, Error> {
    match statement {
        Statement::Select(_) | Statement::Explain { .. } => {
            Err(Error::Edit("SELECT does not change files (nor EXPLAIN); use a query instead".into()))
        }
        Statement::Update { target, sets } => plan_update(target, sets, registry, opts),
        Statement::Delete { target } => plan_delete(target, registry, opts),
        Statement::Insert { file, position, values } => plan_insert(file, position, values, registry, opts),
        Statement::Upsert { entity, file, values } => plan_upsert(entity, file, values, registry, opts),
        Statement::Rename { target, to } => plan_rename(target, to, registry, opts),
    }
}
