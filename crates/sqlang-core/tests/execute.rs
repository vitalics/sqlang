//! Core execution tests use a tiny backend so failures are independent of JS parsing.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use sqlang_core::{Category, CodeNode, KindDef, Language, Registry, Value, execute};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "sqlang-core-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn write(&self, name: &str, source: &str) {
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, source).unwrap();
    }

    fn run(&self, query: &str) -> sqlang_core::Output {
        execute(query, &Registry::new().register(Mock), &self.0).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

struct Mock;
const MOCK_KINDS: &[KindDef] = &[KindDef::new("invocation", Category::Call, "mock call")];

impl Language for Mock {
    fn id(&self) -> &'static str {
        "mock"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["mock"]
    }
    fn kinds(&self) -> &'static [KindDef] {
        MOCK_KINDS
    }
    fn version(&self) -> &'static str {
        "1"
    }

    fn extract(&self, path: &Path, source: &str) -> Result<Vec<CodeNode>, String> {
        if source.contains("BROKEN") {
            return Err("deliberate parse failure".into());
        }
        Ok(source
            .lines()
            .enumerate()
            .filter(|(_, line)| !line.is_empty())
            .map(|(i, name)| CodeNode {
                kind: "invocation",
                category: Category::Call,
                lang: "mock",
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
                end_column: name.chars().count() + 1,
                meta: BTreeMap::new(),
                extra: BTreeMap::new(),
            })
            .collect())
    }
}

fn names(rows: &[CodeNode]) -> Vec<&str> {
    rows.iter().map(|r| r.name.as_str()).collect()
}

#[test]
fn scans_supported_files_in_path_then_source_order() {
    let f = Fixture::new();
    f.write("z.mock", "zeta\nlast");
    f.write("a.mock", "alpha\nbeta");
    f.write("nested/b.mock", "nested");
    f.write("skip.txt", "unsupported");

    let out = f.run("SELECT call AS c FROM '*.mock'");
    assert!(out.warnings.is_empty());
    assert_eq!(
        names(&out.rows),
        ["alpha", "beta", "nested", "zeta", "last"]
    );
    assert_eq!(out.rows[0].meta["path"], Value::from("a.mock"));
    assert_eq!(out.rows[2].meta["path"], Value::from("nested/b.mock"));
    assert_eq!(out.rows[0].line, 1);
    assert_eq!(out.rows[1].line, 2);
}

#[test]
fn relative_glob_and_multiple_globs_select_expected_files() {
    let f = Fixture::new();
    f.write("a.mock", "root");
    f.write("nested/b.mock", "nested");
    f.write("other/c.mock", "other");

    assert_eq!(
        names(&f.run("SELECT invocation FROM 'nested/*.mock'").rows),
        ["nested"]
    );
    assert_eq!(
        names(&f.run("SELECT call FROM 'a.mock', 'other/*.mock'").rows),
        ["root", "other"]
    );
}

#[test]
fn where_order_and_limit_apply_to_all_matching_files() {
    let f = Fixture::new();
    f.write("a.mock", "alpha\nbeta");
    f.write("z.mock", "zeta");

    let out =
        f.run("SELECT call AS c FROM '*.mock' WHERE c.name LIKE '%a' ORDER BY c.name DESC LIMIT 2");
    assert_eq!(names(&out.rows), ["zeta", "beta"]);
    let out = f.run("SELECT call AS c FROM '*.mock' WHERE c.name LIKE '%a' LIMIT 1");
    assert_eq!(names(&out.rows), ["alpha"]);
}

#[test]
fn projection_and_meta_filter_use_the_same_row() {
    let f = Fixture::new();
    f.write("a.mock", "alpha");

    let out = f.run("SELECT call AS c (name, meta.path) FROM '*.mock' WHERE c.meta.size > 0 AND c.name = 'alpha'");
    assert_eq!(out.rows.len(), 1);
    let projected = &out.projected()[0];
    assert_eq!(projected.get(&"name".into()), Value::from("alpha"));
    assert_eq!(
        projected.get(&"meta".into()).get(&"path".into()),
        Value::from("a.mock")
    );
    assert_eq!(projected.get(&"text".into()), Value::Null);
}

#[test]
fn parse_failure_warns_and_other_files_still_return_rows() {
    let f = Fixture::new();
    f.write("a.mock", "BROKEN");
    f.write("b.mock", "ok");

    let out = f.run("SELECT call FROM '*.mock'");
    assert_eq!(names(&out.rows), ["ok"]);
    assert_eq!(out.warnings.len(), 1);
    assert!(out.warnings[0].contains("a.mock: deliberate parse failure"));
}

#[test]
fn evaluation_error_is_returned_and_boolean_operators_short_circuit() {
    let f = Fixture::new();
    f.write("a.mock", "alpha");
    let registry = Registry::new().register(Mock);
    let err = execute(
        "SELECT call AS c FROM '*.mock' WHERE unknown.name = 'x'",
        &registry,
        &f.0,
    )
    .unwrap_err();
    assert!(err.to_string().contains("unknown identifier 'unknown'"));

    assert_eq!(
        names(
            &f.run("SELECT call AS c FROM '*.mock' WHERE c.name = 'alpha' OR unknown.name = 'x'")
                .rows
        ),
        ["alpha"]
    );
    assert!(
        f.run("SELECT call AS c FROM '*.mock' WHERE c.name = 'other' AND unknown.name = 'x'")
            .rows
            .is_empty()
    );
}
