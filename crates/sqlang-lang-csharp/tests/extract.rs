use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use sqlang_core::{Language, Options, Registry, Value, execute, parse_statement, plan};
use sqlang_lang_csharp::CSharp;

const SOURCE: &str = "\
using System;
using IO = System.IO;

namespace Demo;

public interface IReader { int Read(); }
public record Item(int Value);
public class Store {
    private int count = 0;
    public int Value { get; set; }
    public Store() { count = 1; }
    public int Run(int x) {
        Func<int, int> callback = n => Add(n, x);
        Console.WriteLine(callback(2));
        return count;
    }
    private int Add(int a, int b) => a + b;
}
";

#[test]
fn extracts_types_members_nested_calls_and_imports() {
    let rows = CSharp.extract(Path::new("Store.cs"), SOURCE).unwrap();
    let has = |kind: &str, name: &str| rows.iter().any(|r| r.kind == kind && r.name == name);
    assert!(has("namespace", "Demo"));
    assert!(has("interface", "IReader"));
    assert!(has("record", "Item"));
    assert!(has("class", "Store"));
    assert!(has("field", "count"));
    assert!(has("property", "Value"));
    assert!(has("constructor", "Store"));
    assert!(has("method", "Run"));
    assert!(has("method", "Add"));
    assert!(rows.iter().any(|r| r.kind == "lambda"));
    assert!(has("call", "Add"));
    assert!(has("call", "Console.WriteLine"));
    assert!(has("import", "System"));
    assert!(has("import", "System.IO"));
}

#[test]
fn spans_positions_and_spans_only_match_source() {
    let rows = CSharp.extract(Path::new("Store.cs"), SOURCE).unwrap();
    let call = rows
        .iter()
        .find(|r| r.kind == "call" && r.name == "Add")
        .unwrap();
    assert_eq!(&SOURCE[call.start..call.end], "Add(n, x)");
    assert_eq!(call.text, "Add(n, x)");
    assert!(call.line > 1 && call.column > 1);
    let spans = CSharp.extract_spans(Path::new("Store.cs"), SOURCE).unwrap();
    assert_eq!(spans.len(), rows.len());
    assert!(spans.iter().all(|r| r.text.is_empty()));
}

#[test]
fn invalid_csharp_is_rejected_for_writes() {
    assert!(
        CSharp
            .check(Path::new("Broken.cs"), "class Broken { void F( {")
            .is_err()
    );
}

#[test]
fn test_attributes_and_declared_kinds() {
    let source = "class Tests { [Fact] public void Works() {} public void Helper() {} }";
    let rows = CSharp.extract(Path::new("Tests.cs"), source).unwrap();
    let test = rows.iter().find(|r| r.name == "Works").unwrap();
    let helper = rows.iter().find(|r| r.name == "Helper").unwrap();
    assert_eq!(test.extra.get("test"), Some(&Value::Bool(true)));
    assert!(!helper.extra.contains_key("test"));
    assert!(
        rows.iter()
            .all(|r| CSharp.kinds().iter().any(|k| k.name == r.kind))
    );
}

#[test]
fn rename_using_target_preserves_local_alias() {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "sqlang-csharp-test-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("Store.cs");
    let source = "using IO = System.IO;\nclass Store { void Run() {} }\n";
    std::fs::write(&file, source).unwrap();
    let statement = parse_statement(
        "UPDATE import AS i FROM '*.cs' SET i.name = 'System.Text' WHERE i.name = 'System.IO'",
    )
    .unwrap();
    let planned = plan(
        &statement,
        &Registry::new().register(CSharp),
        &Options::new(&dir),
    )
    .unwrap();
    assert_eq!(planned.edits(), 1);
    assert!(planned.diff().contains("using IO = System.Text;"));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), source);
    planned.apply().unwrap();
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("using IO = System.Text;")
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn sql_query_filters_csharp_usings_by_source_path() {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "sqlang-csharp-query-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("Store.cs"), SOURCE).unwrap();
    let out = execute(
        "SELECT import AS i (name) FROM '*.cs' WHERE i.extra.path = 'System.IO'",
        &Registry::new().register(CSharp),
        &dir,
    )
    .unwrap();
    assert!(out.warnings.is_empty());
    let rows = out.projected();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].get(&Value::from("name")), Value::from("System.IO"));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn rename_member_call_preserves_receiver() {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "sqlang-csharp-rename-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("Store.cs");
    std::fs::write(
        &file,
        "class Store { void Run() { Console.WriteLine(1); } }\n",
    )
    .unwrap();
    let statement = parse_statement(
        "UPDATE call AS c FROM '*.cs' SET c.name = 'Print' WHERE c.name = 'Console.WriteLine'",
    )
    .unwrap();
    plan(
        &statement,
        &Registry::new().register(CSharp),
        &Options::new(&dir),
    )
    .unwrap()
    .apply()
    .unwrap();
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("Console.Print(1)")
    );
    std::fs::remove_dir_all(dir).unwrap();
}
