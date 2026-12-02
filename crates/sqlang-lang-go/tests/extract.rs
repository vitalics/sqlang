use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use sqlang_core::{Language, Options, Registry, Value, execute, parse_statement, plan};
use sqlang_lang_go::Go;

const SOURCE: &str = "\
package demo

import (
    \"fmt\"
    alias \"example.org/service\"
)

type Store struct { Value int }
type Reader interface { Read() int }
type ID = int

func Add(x int, y int) int { return x + y }
func (s Store) Run() {
    callback := func(n int) int { return Add(n, 1) }
    fmt.Println(callback(2))
    alias.Call()
}
";

#[test]
fn extracts_definitions_nested_calls_and_imports() {
    let rows = Go.extract(Path::new("demo.go"), SOURCE).unwrap();
    let has = |kind: &str, name: &str| rows.iter().any(|r| r.kind == kind && r.name == name);
    assert!(has("package", "demo"));
    assert!(has("struct", "Store"));
    assert!(has("interface", "Reader"));
    assert!(has("typeAlias", "ID"));
    assert!(has("function", "Add"));
    assert!(has("method", "Run"));
    assert!(has("lambda", "<anonymous>"));
    assert!(has("call", "Add"));
    assert!(has("call", "fmt.Println"));
    assert!(has("call", "alias.Call"));
    assert!(has("import", "fmt"));
    assert!(has("import", "service"));
}

#[test]
fn spans_positions_and_spans_only_match_source() {
    let rows = Go.extract(Path::new("demo.go"), SOURCE).unwrap();
    let call = rows
        .iter()
        .find(|r| r.kind == "call" && r.name == "Add")
        .unwrap();
    assert_eq!(&SOURCE[call.start..call.end], "Add(n, 1)");
    assert_eq!(call.text, "Add(n, 1)");
    assert!(call.line > 1 && call.column > 1);
    let spans = Go.extract_spans(Path::new("demo.go"), SOURCE).unwrap();
    assert_eq!(spans.len(), rows.len());
    assert!(spans.iter().all(|r| r.text.is_empty()));
}

#[test]
fn invalid_go_is_rejected_for_writes() {
    assert!(
        Go.check(Path::new("demo.go"), "package demo\nfunc Broken( {")
            .is_err()
    );
}

#[test]
fn test_file_conventions_and_declared_kinds() {
    let source = "package demo\nfunc TestAdd(t *testing.T) {}\nfunc helper() {}\n";
    let rows = Go.extract(Path::new("demo_test.go"), source).unwrap();
    let test = rows.iter().find(|r| r.name == "TestAdd").unwrap();
    let helper = rows.iter().find(|r| r.name == "helper").unwrap();
    assert_eq!(test.extra.get("test"), Some(&Value::Bool(true)));
    assert!(!helper.extra.contains_key("test"));
    assert!(
        rows.iter()
            .all(|r| Go.kinds().iter().any(|k| k.name == r.kind))
    );
}

#[test]
fn replace_import_specifier_is_a_dry_run_until_applied() {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "sqlang-go-test-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("main.go");
    let source =
        "package demo\nimport alias \"example.org/service\"\nfunc run() { alias.Call() }\n";
    std::fs::write(&file, source).unwrap();
    let statement =
        parse_statement("UPDATE import AS i FROM '*.go' SET i.text = 'svc \"example.org/service\"' WHERE i.name = 'service'")
            .unwrap();
    let planned = plan(
        &statement,
        &Registry::new().register(Go),
        &Options::new(&dir),
    )
    .unwrap();
    assert_eq!(planned.edits(), 1);
    assert!(
        planned
            .diff()
            .contains("import svc \"example.org/service\"")
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), source);
    planned.apply().unwrap();
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("import svc \"example.org/service\"")
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn sql_query_filters_go_imports_by_source_path() {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "sqlang-go-query-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("main.go"), SOURCE).unwrap();
    let out = execute(
        "SELECT import AS i (name) FROM '*.go' WHERE i.extra.path = 'example.org/service'",
        &Registry::new().register(Go),
        &dir,
    )
    .unwrap();
    assert!(out.warnings.is_empty());
    let rows = out.projected();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].get(&Value::from("name")), Value::from("service"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn rename_selector_call_preserves_receiver() {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "sqlang-go-rename-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("main.go");
    std::fs::write(&file, "package demo\nfunc run() { fmt.Println(1) }\n").unwrap();
    let statement = parse_statement(
        "UPDATE call AS c FROM '*.go' SET c.name = 'Print' WHERE c.name = 'fmt.Println'",
    )
    .unwrap();
    plan(
        &statement,
        &Registry::new().register(Go),
        &Options::new(&dir),
    )
    .unwrap()
    .apply()
    .unwrap();
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("fmt.Print(1)")
    );
    std::fs::remove_dir_all(dir).unwrap();
}
