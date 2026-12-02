//! Token-lean text rendering of query results for agents.
//!
//! - No `text` selected → a tab-separated table under one header line.
//! - `text` selected → one block per row: a header line, then the code.
//! - `path` + `line` (+ `column`, `endLine`, `endColumn`) become one
//!   `path:line:col-endLine:endCol` cell, the form editors and agents open.
//! - In tables, rows of one file are grouped under a path line, so the path
//!   is not repeated: `src/a.ts` then `  12:5  name`.
//! - Skipped files are listed by path only (parse messages cost tokens and
//!   rarely matter to the question).
//! - Nested objects are flattened (`meta.size`, `f.name`); lists are compact
//!   JSON; null is `-`.

use std::collections::BTreeMap;

use sqlang_core::Value;

const MAX_WARNINGS: usize = 3;
/// Hidden key: the main row's path, kept for grouping after `loc` is built.
const PATH: &str = "\0path";

fn flatten(prefix: &str, v: &Value, out: &mut BTreeMap<String, Value>) {
    match v {
        Value::Map(m) if !m.is_empty() => {
            for (k, v) in m {
                flatten(&format!("{prefix}{k}."), v, out);
            }
        }
        _ => {
            out.insert(prefix.trim_end_matches('.').to_owned(), v.clone());
        }
    }
}

fn scalar(v: &Value) -> String {
    match v {
        Value::Null => "-".into(),
        Value::Bool(b) => b.to_string(),
        Value::Num(n) if n.fract() == 0.0 && n.abs() < 9e15 => format!("{}", *n as i64),
        Value::Num(n) => n.to_string(),
        Value::Str(s) => s.clone(),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

/// Merge `{p}path`, `{p}line`, ... into `{p}loc`, for every prefix (join alias).
fn merge_locations(row: &mut BTreeMap<String, Value>) {
    let prefixes: Vec<String> = row
        .keys()
        .filter_map(|k| k.strip_suffix("path").filter(|p| p.is_empty() || p.ends_with('.')).map(str::to_owned))
        .collect();
    for p in prefixes {
        let key = |f: &str| format!("{p}{f}");
        if !row.contains_key(&key("line")) {
            continue;
        }
        let take = |row: &mut BTreeMap<String, Value>, f: &str| row.remove(&key(f)).map(|v| scalar(&v));
        let path = take(row, "path").unwrap_or_default();
        if p.is_empty() {
            row.insert(PATH.to_owned(), Value::Str(path.clone()));
        }
        let mut loc = format!("{path}:{}", take(row, "line").unwrap_or_default());
        if let Some(c) = take(row, "column") {
            loc.push_str(&format!(":{c}"));
        }
        if let Some(l) = take(row, "endLine") {
            loc.push_str(&format!("-{l}"));
            if let Some(c) = take(row, "endColumn") {
                loc.push_str(&format!(":{c}"));
            }
        }
        row.insert(key("loc"), Value::Str(loc));
    }
}

fn is_text(k: &str) -> bool {
    k == "text" || k.ends_with(".text")
}

/// Location columns first, then the rest in name order.
fn column_order(keys: &[String]) -> Vec<String> {
    let mut cols: Vec<String> = keys.to_vec();
    cols.sort_by_key(|k| (!(k == "loc" || k.ends_with(".loc")), k.clone()));
    cols
}

fn warnings_line(warnings: &[String]) -> String {
    if warnings.is_empty() {
        return String::new();
    }
    // Warnings are `path: message`; keep the path.
    let shown: Vec<&str> = warnings.iter().take(MAX_WARNINGS).map(|w| w.split(": ").next().unwrap_or(w)).collect();
    let more = warnings.len().saturating_sub(MAX_WARNINGS);
    let tail = if more > 0 { format!(" (+{more} more)") } else { String::new() };
    format!("\n! {} file(s) skipped: {}{tail}", warnings.len(), shown.join("; "))
}

/// `files`: how many source files the query searched; shown in the header so
/// an agent can trust that the answer is complete (0 = unknown, omitted).
#[cfg(test)]
pub fn render(rows: &[Value], warnings: &[String], files: usize) -> String {
    render_with(rows, warnings, files, None)
}

/// `coverage`: what a name query covered, appended to the header line.
pub fn render_with(rows: &[Value], warnings: &[String], files: usize, coverage: Option<&str>) -> String {
    let mut scope = if files > 0 { format!(" · {files} files searched") } else { String::new() };
    if let Some(c) = coverage {
        scope.push_str(&format!(" · {c}"));
    }
    if rows.is_empty() {
        return format!("0 rows{scope}{}", warnings_line(warnings));
    }
    let flat: Vec<BTreeMap<String, Value>> = rows
        .iter()
        .map(|r| {
            let mut m = BTreeMap::new();
            flatten("", r, &mut m);
            merge_locations(&mut m);
            m
        })
        .collect();
    let mut keys: Vec<String> = Vec::new();
    for r in &flat {
        for k in r.keys() {
            if !keys.contains(k) {
                keys.push(k.clone());
            }
        }
    }
    // A null JOIN side flattens to its bare alias (`f`); drop it when other
    // rows have that alias's columns (`f.loc`), so it shows as `-` there.
    let nested: Vec<String> = keys.iter().filter(|k| keys.iter().any(|o| o.starts_with(&format!("{k}.")))).cloned().collect();
    keys.retain(|k| !nested.contains(k) && k != PATH);
    let cols = column_order(&keys);
    let (text_cols, head_cols): (Vec<_>, Vec<_>) = cols.into_iter().partition(|k| is_text(k));
    let cell = |r: &BTreeMap<String, Value>, k: &str| r.get(k).map_or_else(|| "-".to_owned(), scalar);

    let mut out = String::new();
    if text_cols.is_empty() {
        // Table. Tabs / newlines inside values are escaped so rows stay one line.
        let grouped = head_cols.first().is_some_and(|k| k == "loc") && flat.iter().all(|r| r.contains_key(PATH));
        // Name the location column after what it holds: line[:col][-endLine[:endCol]].
        let first = rows.first().and_then(|r| if let Value::Map(m) = r { Some(m) } else { None });
        let has = |k: &str| first.is_some_and(|m| m.contains_key(k));
        let loc_label = format!(
            "line{}{}{}",
            if has("column") { ":col" } else { "" },
            if has("endLine") { "-endLine" } else { "" },
            if has("endColumn") { ":endCol" } else { "" }
        );
        let header: Vec<&str> =
            head_cols.iter().map(|k| if grouped && k == "loc" { loc_label.as_str() } else { k.as_str() }).collect();
        out.push_str(&format!("{} rows{scope}\n{}", rows.len(), header.join("\t")));
        let mut current: Option<String> = None;
        for r in &flat {
            let mut line: Vec<String> =
                head_cols.iter().map(|k| cell(r, k).replace('\t', "\\t").replace('\n', "\\n")).collect();
            if grouped {
                let path = cell(r, PATH);
                line[0] = format!("  {}", line[0].strip_prefix(&format!("{path}:")).unwrap_or(&line[0]));
                if current.as_deref() != Some(path.as_str()) {
                    out.push('\n');
                    out.push_str(&path);
                    current = Some(path);
                }
            }
            out.push('\n');
            out.push_str(&line.join("\t"));
        }
    } else {
        // Blocks: `loc name ...` then the code. Header names only when ambiguous.
        out.push_str(&format!("{} rows{scope}", rows.len()));
        for r in &flat {
            out.push_str("\n\n");
            let head: Vec<String> = head_cols
                .iter()
                .filter(|k| r.contains_key(*k))
                .map(|k| if k == "loc" || k.ends_with(".loc") { cell(r, k) } else { format!("{k}={}", cell(r, k)) })
                .collect();
            out.push_str(&head.join(" "));
            for t in &text_cols {
                if let Some(v) = r.get(t) {
                    if text_cols.len() > 1 {
                        out.push_str(&format!("\n[{t}]"));
                    }
                    out.push('\n');
                    out.push_str(&scalar(v));
                }
            }
        }
    }
    out.push_str(&warnings_line(warnings));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(pairs: &[(&str, Value)]) -> Value {
        Value::Map(pairs.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect())
    }

    #[test]
    fn table_merges_location() {
        let r = row(&[("path", "a.ts".into()), ("line", Value::Num(3.0)), ("column", Value::Num(5.0)), ("name", "f".into())]);
        assert_eq!(render(&[r], &[], 0), "1 rows\nline:col\tname\na.ts\n  3:5\tf");
    }

    #[test]
    fn table_groups_rows_by_file() {
        let r = |p: &str, l: f64| row(&[("path", p.into()), ("line", Value::Num(l))]);
        assert_eq!(render(&[r("a.ts", 1.0), r("a.ts", 9.0), r("b.ts", 2.0)], &[], 0), "3 rows\nline\na.ts\n  1\n  9\nb.ts\n  2");
    }

    #[test]
    fn blocks_when_text_selected() {
        let r = row(&[("path", "a.ts".into()), ("line", Value::Num(1.0)), ("text", "f()\n  x".into())]);
        assert_eq!(render(&[r], &[], 0), "1 rows\n\na.ts:1\nf()\n  x");
    }

    #[test]
    fn lists_null_and_escapes() {
        let r = row(&[("args", Value::List(vec!["a\tb".into(), "<fn>".into()])), ("generics", Value::Null)]);
        assert_eq!(render(&[r], &[], 0), "1 rows\nargs\tgenerics\n[\"a\\tb\",\"<fn>\"]\t-");
    }

    #[test]
    fn joined_rows_flatten_by_alias() {
        let c = row(&[("name", "add".into())]);
        let f = row(&[("path", "lib.ts".into()), ("line", Value::Num(1.0))]);
        let r = row(&[("c", c), ("f", f)]);
        assert_eq!(render(&[r, row(&[("c", row(&[("name", "x".into())])), ("f", Value::Null)])], &[], 0),
            "2 rows\nf.loc\tc.name\nlib.ts:1\tadd\n-\tx");
    }

    #[test]
    fn files_searched_in_header() {
        let r = row(&[("name", "f".into())]);
        assert_eq!(render(&[r], &[], 609), "1 rows · 609 files searched\nname\nf");
        assert_eq!(render(&[], &[], 12), "0 rows · 12 files searched");
    }

    #[test]
    fn empty_and_warnings() {
        let w: Vec<String> = (0..5).map(|i| format!("f{i}.ts: bad")).collect();
        assert_eq!(render(&[], &w, 0), "0 rows\n! 5 file(s) skipped: f0.ts; f1.ts; f2.ts (+2 more)");
    }
}
