use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use sqlang_core::{Category, CodeNode, KindDef, Language, Registry, Value, execute};

struct Lines;
const KINDS: &[KindDef] = &[KindDef::new("item", Category::Call, "one item per line")];

impl Language for Lines {
    fn id(&self) -> &'static str {
        "lines"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["rows"]
    }
    fn version(&self) -> &'static str {
        "1"
    }
    fn kinds(&self) -> &'static [KindDef] {
        KINDS
    }
    fn extract(&self, path: &Path, source: &str) -> Result<Vec<CodeNode>, String> {
        Ok(source
            .lines()
            .enumerate()
            .map(|(i, name)| CodeNode {
                kind: "item",
                category: Category::Call,
                lang: "lines",
                name: name.into(),
                args: vec![],
                generics: vec![],
                text: name.into(),
                file: path.into(),
                start: 0,
                end: name.len(),
                name_span: None,
                stmt_span: None,
                line: i + 1,
                column: 1,
                end_line: i + 1,
                end_column: name.len() + 1,
                meta: BTreeMap::new(),
                extra: BTreeMap::new(),
            })
            .collect())
    }
}

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "sqlang-join-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("left.rows"), "a\nb\nb").unwrap();
        std::fs::write(path.join("right.rows"), "b\nc").unwrap();
        Self(path)
    }
    fn rows(&self, kind: &str) -> Vec<Value> {
        let sql = format!(
            "SELECT item AS l (l.name, r.name) FROM 'left.rows' {kind} JOIN item AS r IN 'right.rows' ON l.name = r.name"
        );
        let output = execute(&sql, &Registry::new().register(Lines), &self.0).unwrap();
        assert!(output.warnings.is_empty());
        output.projected()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn pair(row: &Value) -> (Value, Value) {
    (
        row.get(&"l".into()).get(&"name".into()),
        row.get(&"r".into()).get(&"name".into()),
    )
}

#[test]
fn inner_join_keeps_duplicate_matches() {
    let f = Fixture::new();
    let pairs: Vec<_> = f.rows("INNER").iter().map(pair).collect();
    assert_eq!(pairs, [("b".into(), "b".into()), ("b".into(), "b".into())]);
}

#[test]
fn outer_joins_preserve_unmatched_sides() {
    let f = Fixture::new();
    let left: Vec<_> = f.rows("LEFT").iter().map(pair).collect();
    assert_eq!(
        left,
        [
            ("a".into(), Value::Null),
            ("b".into(), "b".into()),
            ("b".into(), "b".into())
        ]
    );
    let right: Vec<_> = f.rows("RIGHT").iter().map(pair).collect();
    assert_eq!(
        right,
        [
            ("b".into(), "b".into()),
            ("b".into(), "b".into()),
            (Value::Null, "c".into())
        ]
    );
    let full: Vec<_> = f.rows("FULL").iter().map(pair).collect();
    assert_eq!(
        full,
        [
            ("a".into(), Value::Null),
            ("b".into(), "b".into()),
            ("b".into(), "b".into()),
            (Value::Null, "c".into())
        ]
    );
}
