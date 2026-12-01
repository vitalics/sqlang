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

pub fn validate(fields: &[FieldPath]) -> Result<(), Error> {
    for f in fields {
        let root = f[0].as_str();
        if root != "*" && !FIELDS.contains(&root) {
            return Err(Error::UnknownField(f.join(".")));
        }
        if root == "*" && f.len() > 1 {
            return Err(Error::UnknownField(f.join(".")));
        }
    }
    Ok(())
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
