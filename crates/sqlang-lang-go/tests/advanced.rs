use std::path::Path;

use sqlang_core::{Language, Value};
use sqlang_lang_go::Go;

fn row<'a>(rows: &'a [sqlang_core::CodeNode], kind: &str, name: &str) -> &'a sqlang_core::CodeNode {
    rows.iter()
        .find(|r| r.kind == kind && r.name == name)
        .unwrap_or_else(|| panic!("missing {kind} {name}"))
}

#[test]
fn generic_types_methods_and_grouped_declarations() {
    let source = r#"package demo
import (
    "context"
    log "example.org/logging"
)
type Box[T any] struct { Value T }
type Reader[T any] interface { Read(context.Context) T }
var first, second = 1, 2
const limit = 10
func (b *Box[T]) Get(ctx context.Context) T { return b.Value }
"#;
    Go.check(Path::new("demo.go"), source).unwrap();
    let rows = Go.extract(Path::new("demo.go"), source).unwrap();
    assert!(!row(&rows, "struct", "Box").generics.is_empty());
    assert!(!row(&rows, "interface", "Reader").generics.is_empty());
    assert!(row(&rows, "method", "Get").extra.contains_key("receiver"));
    assert!(row(&rows, "variable", "first").stmt_span.is_none());
    assert!(row(&rows, "variable", "second").stmt_span.is_none());
    assert!(row(&rows, "constant", "limit").stmt_span.is_some());
    assert_eq!(
        row(&rows, "import", "logging").extra.get("path"),
        Some(&Value::from("example.org/logging"))
    );
}

#[test]
fn nested_calls_callback_defer_and_goroutine_are_distinct() {
    let source = r#"package demo
func Run() {
    defer logger.Close()
    go worker.Start(1)
    apply(func(n int) int { return add(n, 1) }, 2)
    result := outer(inner(3))
    _ = result
}
"#;
    Go.check(Path::new("demo.go"), source).unwrap();
    let rows = Go.extract(Path::new("demo.go"), source).unwrap();
    for name in [
        "logger.Close",
        "worker.Start",
        "apply",
        "add",
        "outer",
        "inner",
    ] {
        row(&rows, "call", name);
    }
    assert_eq!(row(&rows, "call", "apply").args[0], Value::from("<fn>"));
    assert!(rows.iter().any(|r| r.kind == "lambda"));
    let inner = row(&rows, "call", "inner");
    assert_eq!(&source[inner.start..inner.end], "inner(3)");
}

#[test]
fn comments_and_strings_do_not_create_call_rows() {
    let source = "package demo\nfunc Run() {\n // Ghost()\n _ = \"Phantom()\"\n Real()\n}\n";
    let rows = Go.extract(Path::new("demo.go"), source).unwrap();
    let calls: Vec<_> = rows
        .iter()
        .filter(|r| r.kind == "call")
        .map(|r| r.name.as_str())
        .collect();
    assert_eq!(calls, ["Real"]);
}

#[test]
fn generic_call_and_multiline_arguments_preserve_type_args_and_positions() {
    let source = r#"package demo
func Map[T any](item T, fn func(T) T) T { return fn(item) }
func Run() {
    result := Map[int](
        3,
        func(n int) int { return n + 1 },
    )
    _ = result
}"#;
    Go.check(Path::new("demo.go"), source).unwrap();
    let rows = Go.extract(Path::new("demo.go"), source).unwrap();
    let definition = row(&rows, "function", "Map");
    assert!(!definition.generics.is_empty());
    let call = row(&rows, "call", "Map[int]");
    assert!(call.text.contains("func(n int) int"));
    assert_eq!(call.args.len(), 2);
    assert_eq!(call.args[0], Value::Num(3.0));
    assert_eq!(call.args[1], Value::from("<fn>"));
    assert_eq!(call.line, 4);
    assert!(call.end_line > call.line);
}

#[test]
fn grouped_imports_and_blank_import_have_safe_edit_spans() {
    let source = "package demo\nimport (\n \"fmt\"\n _ \"example.org/driver\"\n)\nimport alias \"example.org/service\"\n";
    let rows = Go.extract(Path::new("demo.go"), source).unwrap();
    assert!(row(&rows, "import", "fmt").stmt_span.is_none());
    // Convention shared by all languages: name = what is imported (last path
    // segment), extra.local = the alias (`_` for a blank import).
    let blank = row(&rows, "import", "driver");
    assert!(blank.stmt_span.is_none());
    assert_eq!(blank.extra.get("local"), Some(&Value::from("_")));
    let aliased = row(&rows, "import", "service");
    let (start, end) = aliased.stmt_span.unwrap();
    assert_eq!(&source[start..end], "import alias \"example.org/service\"");
    assert_eq!(aliased.extra.get("local"), Some(&Value::from("alias")));
    // The imported name lives in the path string: rename the alias with SET local.
    assert!(aliased.name_span.is_none());
    assert!(row(&rows, "import", "fmt").name_span.is_none());
}

#[test]
fn literal_arguments_and_implicit_import_binding() {
    let source = "package demo\nimport \"example.org/service\"\nfunc Run() { service.Call(true, false, nil, 1_000, 2.5, `raw`) }\n";
    Go.check(Path::new("demo.go"), source).unwrap();
    let rows = Go.extract(Path::new("demo.go"), source).unwrap();
    let imported = row(&rows, "import", "service");
    assert_eq!(imported.extra.get("local"), None);
    assert!(imported.name_span.is_none());
    let call = row(&rows, "call", "service.Call");
    assert_eq!(
        call.args,
        [
            Value::Bool(true),
            Value::Bool(false),
            Value::Null,
            Value::Num(1000.0),
            Value::Num(2.5),
            Value::from("raw"),
        ]
    );
    let (a, b) = call.name_span.unwrap();
    assert_eq!(&source[a..b], "Call");
    let spans = Go.extract_spans(Path::new("demo.go"), source).unwrap();
    assert!(spans.iter().all(|r| r.text.is_empty()));
    assert_eq!(spans.len(), rows.len());
}

#[test]
fn generic_interface_method_and_embedded_member() {
    let source = "package p\ntype Reader[T any] interface {\n Read(T) (T, error)\n io.Reader\n}\n";
    Go.check(Path::new("a.go"), source).unwrap();
    let rows = Go.extract(Path::new("a.go"), source).unwrap();
    let iface = row(&rows, "interface", "Reader");
    assert_eq!(iface.generics, ["T any"]);
    let method = row(&rows, "method", "Read");
    assert_eq!(method.extra.get("interface"), Some(&Value::from("Reader")));
    assert_eq!(method.args, [Value::from("T")]);
    assert_eq!(
        method.extra.get("returns"),
        Some(&Value::from("(T, error)"))
    );
    assert!(
        !rows
            .iter()
            .any(|r| r.kind == "method" && r.name == "Reader")
    );
}

#[test]
fn defined_types_short_bindings_and_literal_arguments() {
    let source = "package demo\ntype UserID string\nfunc Run() {\n first, second := 1, 2\n sink(true, false, nil, 1_000, 1.5, `raw`)\n _ = first\n _ = second\n}\n";
    Go.check(Path::new("demo.go"), source).unwrap();
    let rows = Go.extract(Path::new("demo.go"), source).unwrap();
    assert_eq!(
        row(&rows, "definedType", "UserID").extra.get("type"),
        Some(&Value::from("string"))
    );
    assert!(row(&rows, "variable", "first").stmt_span.is_none());
    assert!(row(&rows, "variable", "second").stmt_span.is_none());
    let call = row(&rows, "call", "sink");
    assert_eq!(
        call.args,
        [
            Value::Bool(true),
            Value::Bool(false),
            Value::Null,
            Value::Num(1000.0),
            Value::Num(1.5),
            Value::from("raw")
        ]
    );
}
