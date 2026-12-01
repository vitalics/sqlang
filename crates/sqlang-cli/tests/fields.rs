//! Field selection end-to-end: meta only when asked, WHERE still sees everything.

mod common;
use common::{field, rows};
use sqlang_core::Value;

fn keys(v: &Value) -> Vec<String> {
    match v {
        Value::Map(m) => m.keys().cloned().collect(),
        _ => panic!("not a map"),
    }
}

#[test]
fn default_rows_have_no_meta() {
    for r in rows("SELECT call AS c FROM '*.ts'") {
        assert!(!keys(&r).contains(&"meta".into()));
        assert!(!keys(&r).contains(&"file".into()), "absolute path is opt-in");
    }
}

#[test]
fn where_on_meta_works_without_selecting_it() {
    let r = rows("SELECT call AS c (name, line) FROM '*.ts' WHERE c.meta.size > 0 AND c.meta.rights LIKE 'rw%' LIMIT 1");
    assert_eq!(keys(&r[0]), ["line", "name"]);
}

#[test]
fn requested_meta_subfield_only() {
    let r = rows("SELECT call AS c (path, meta.modified) FROM '*.ts' LIMIT 1");
    assert_eq!(keys(&r[0]), ["meta", "path"]);
    assert_eq!(keys(&field(&r[0], "meta")), ["modified"]);
    assert!(matches!(field(&r[0], "meta.modified"), Value::Str(s) if s.ends_with('Z')));
}

#[test]
fn whole_meta_object() {
    let r = rows("SELECT call AS c (meta) FROM '*.ts' LIMIT 1");
    let mut expected = vec!["created", "modified", "path", "size"];
    if cfg!(unix) {
        expected.extend(["mode", "rights"]);
    }
    expected.sort();
    assert_eq!(keys(&field(&r[0], "meta")), expected);
}

#[test]
fn rights_format_on_unix() {
    if cfg!(unix) {
        let r = rows("SELECT call AS c (meta.rights, meta.mode) FROM '*.ts' LIMIT 1");
        assert!(matches!(field(&r[0], "meta.rights"), Value::Str(s) if s.len() == 9));
        assert!(matches!(field(&r[0], "meta.mode"), Value::Str(s) if s.chars().all(|c| c.is_digit(8))));
    }
}
