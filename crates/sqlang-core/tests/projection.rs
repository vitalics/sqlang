//! Field selection on a hand-made row (no language backend involved).

use std::collections::BTreeMap;
use std::path::PathBuf;

use sqlang_core::{Category, CodeNode, Value, parse, project};

fn node() -> CodeNode {
    let mut meta = BTreeMap::new();
    meta.insert("path".into(), Value::from("src/a.ts"));
    meta.insert("size".into(), Value::Num(10.0));
    meta.insert("rights".into(), Value::from("rw-r--r--"));
    CodeNode {
        kind: "call",
        category: Category::Call,
        generics: Vec::new(),
        lang: "js",
        name: "test".into(),
        args: vec![Value::from("x")],
        text: "test('x')".into(),
        file: PathBuf::from("/abs/src/a.ts"),
        start: 0,
        end: 9,
        name_span: None,
        stmt_span: None,
        line: 3,
        column: 5,
        end_line: 3,
        end_column: 14,
        meta,
        extra: BTreeMap::new(),
    }
}

fn keys(v: &Value) -> Vec<&str> {
    match v {
        Value::Map(m) => m.keys().map(String::as_str).collect(),
        _ => panic!("not a map: {v:?}"),
    }
}

fn fields(sql_fields: &str) -> Vec<Vec<String>> {
    parse(&format!("SELECT call AS c ({sql_fields}) FROM '*'")).unwrap().fields.unwrap()
}

#[test]
fn default_excludes_meta_file_and_empty_extra() {
    let v = project(None, &node());
    assert_eq!(
        keys(&v),
        ["args", "category", "column", "endColumn", "endLine", "kind", "lang", "line", "name", "path", "text"],
        "empty generics / extra are omitted"
    );
    assert_eq!(v.get(&"path".into()), Value::from("src/a.ts"), "path is relative");
}

#[test]
fn selected_fields_only() {
    let v = project(Some(&fields("name, line")), &node());
    assert_eq!(keys(&v), ["line", "name"]);
}

#[test]
fn meta_returned_only_when_requested() {
    let v = project(Some(&fields("name, meta")), &node());
    assert_eq!(keys(&v.get(&"meta".into())), ["path", "rights", "size"]);
}

#[test]
fn nested_meta_fields_merge_into_one_object() {
    let v = project(Some(&fields("meta.path, meta.size")), &node());
    assert_eq!(keys(&v), ["meta"]);
    assert_eq!(keys(&v.get(&"meta".into())), ["path", "size"]);
}

#[test]
fn star_returns_everything_including_meta_and_file() {
    let v = project(Some(&fields("*")), &node());
    for k in ["meta", "file", "extra", "text"] {
        assert!(keys(&v).contains(&k), "missing {k}");
    }
}

#[test]
fn missing_nested_key_is_null() {
    let v = project(Some(&fields("meta.nope")), &node());
    assert_eq!(v.get(&"meta".into()).get(&"nope".into()), Value::Null);
}

#[test]
fn generics_returned_when_present() {
    let mut n = node();
    n.generics = vec!["T".into()];
    let v = project(None, &n);
    assert_eq!(v.get(&"generics".into()), Value::List(vec!["T".into()]));
}
