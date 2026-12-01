//! Field selection: `SELECT call AS c (name, line, meta.path) FROM ...`.

use std::collections::BTreeMap;

use crate::Error;
use crate::node::{CodeNode, Value};

/// Top-level row fields a projection may name.
pub const FIELDS: &[&str] = &[
    "kind", "category", "lang", "name", "args", "generics", "text", "path", "file", "line", "column", "endLine",
    "endColumn", "meta", "extra",
];

/// Returned when no field list is given. `meta` and absolute `file` are
/// opt-in: they are large and rarely needed by agents.
const DEFAULT: &[&str] = &[
    "kind", "category", "lang", "name", "args", "generics", "text", "path", "line", "column", "endLine", "endColumn",
    "extra",
];

/// A dotted field path, e.g. `["meta", "path"]`. `["*"]` = every field.
pub type FieldPath = Vec<String>;

/// `join_aliases`: a field may start with one of them (`f.path`, or `f` alone).
pub fn validate(fields: &[FieldPath], join_aliases: &[&str]) -> Result<(), Error> {
    for f in fields {
        let path: &[String] = if join_aliases.contains(&f[0].as_str()) { &f[1..] } else { f };
        let Some(root) = path.first() else { continue }; // whole alias
        if root == "*" && path.len() > 1 || root != "*" && !FIELDS.contains(&root.as_str()) {
            return Err(Error::UnknownField(f.join(".")));
        }
    }
    Ok(())
}

/// A joined row: `{"c": {...}, "f": {...}}`, `null` for an unmatched side.
/// Fields without a join-alias prefix belong to the first (main) alias.
pub fn project_joined(fields: Option<&[FieldPath]>, aliases: &[String], nodes: &[Option<&CodeNode>]) -> Value {
    let mut out = BTreeMap::new();
    for (i, alias) in aliases.iter().enumerate() {
        let side_fields: Option<Vec<FieldPath>> = fields.map(|fs| {
            fs.iter()
                .filter_map(|f| {
                    let is_join_alias = aliases[1..].contains(&f[0]);
                    match (i, is_join_alias) {
                        (0, false) if f.len() == 1 && f[0] == *alias => Some(vec!["*".to_owned()]),
                        (0, false) => Some(f.clone()),
                        (_, true) if f[0] == *alias && f.len() == 1 => Some(vec!["*".to_owned()]),
                        (_, true) if f[0] == *alias => Some(f[1..].to_vec()),
                        _ => None,
                    }
                })
                .collect()
        });
        if side_fields.as_ref().is_some_and(Vec::is_empty) {
            continue; // nothing selected from this side
        }
        let v = match nodes[i] {
            Some(n) => project(side_fields.as_deref(), n),
            None => Value::Null,
        };
        out.insert(alias.clone(), v);
    }
    Value::Map(out)
}

pub fn project(fields: Option<&[FieldPath]>, node: &CodeNode) -> Value {
    let Value::Map(full) = node.to_value() else { unreachable!() };
    let mut out = BTreeMap::new();
    match fields {
        None => {
            for key in DEFAULT {
                let v = &full[*key];
                let empty = matches!(v, Value::Map(m) if m.is_empty()) || matches!(v, Value::List(l) if l.is_empty());
                if (*key == "extra" || *key == "generics") && empty {
                    continue;
                }
                out.insert((*key).to_owned(), v.clone());
            }
        }
        Some(fields) => {
            for f in fields {
                if f[0] == "*" {
                    out.extend(full.iter().map(|(k, v)| (k.clone(), v.clone())));
                    continue;
                }
                let mut v = Value::Map(full.clone());
                for seg in f {
                    v = v.get(&Value::Str(seg.clone()));
                }
                insert_path(&mut out, f, v);
            }
        }
    }
    Value::Map(out)
}

/// `meta.path` → `{"meta": {"path": v}}`, merging with siblings already present.
fn insert_path(map: &mut BTreeMap<String, Value>, path: &[String], v: Value) {
    if path.len() == 1 {
        map.insert(path[0].clone(), v);
        return;
    }
    let child = map.entry(path[0].clone()).or_insert_with(|| Value::Map(BTreeMap::new()));
    if let Value::Map(m) = child {
        insert_path(m, &path[1..], v);
    }
}
