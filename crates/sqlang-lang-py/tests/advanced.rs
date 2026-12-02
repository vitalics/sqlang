use std::path::Path;

use sqlang_core::{Language, Value};
use sqlang_lang_py::Python;

fn row<'a>(rows: &'a [sqlang_core::CodeNode], kind: &str, name: &str) -> &'a sqlang_core::CodeNode {
    rows.iter()
        .find(|r| r.kind == kind && r.name == name)
        .unwrap_or_else(|| panic!("missing {kind} {name}"))
}

#[test]
fn decorators_async_methods_and_edit_spans() {
    let source = "@registered\nclass Service(Base):\n    @cached\n    async def fetch(self, key: str = 'a'):\n        result = client.get(key)\n        return result\n";
    let rows = Python.extract(Path::new("service.py"), source).unwrap();
    let class = row(&rows, "class", "Service");
    let (a, b) = class.stmt_span.unwrap();
    assert!(source[a..b].starts_with("@registered"));
    let method = row(&rows, "method", "fetch");
    let (a, b) = method.stmt_span.unwrap();
    assert!(source[a..b].starts_with("@cached"));
    assert_eq!(
        method.args,
        [Value::from("self"), Value::from("key: str = 'a'")]
    );
    let (a, b) = method.name_span.unwrap();
    assert_eq!(&source[a..b], "fetch");
    assert!(row(&rows, "call", "client.get").stmt_span.is_none());
    assert!(row(&rows, "variable", "result").stmt_span.is_some());
}

#[test]
fn imports_aliases_relative_modules_and_delete_spans() {
    let source = "import os.path as path, json\nfrom ..core import fetch as load, helper\nfrom pkg import single\n";
    let rows = Python.extract(Path::new("service.py"), source).unwrap();
    let path = row(&rows, "import", "os.path");
    assert_eq!(path.extra.get("local"), Some(&Value::from("path")));
    assert!(path.stmt_span.is_none());
    let fetch = row(&rows, "import", "fetch");
    assert_eq!(fetch.extra.get("module"), Some(&Value::from("..core")));
    assert_eq!(fetch.extra.get("from"), Some(&Value::Bool(true)));
    assert!(fetch.stmt_span.is_none());
    let single = row(&rows, "import", "single");
    let (a, b) = single.stmt_span.unwrap();
    assert_eq!(&source[a..b], "from pkg import single");
    assert!(
        rows.iter()
            .all(|r| Python.kinds().iter().any(|k| k.name == r.kind))
    );
}

#[test]
fn destructuring_and_unicode_positions_do_not_claim_renameable_names() {
    let source = "# café\nfirst, second = pair()\nprint('é')\n";
    let rows = Python.extract(Path::new("service.py"), source).unwrap();
    let assignment = rows
        .iter()
        .find(|r| r.kind == "variable" && r.name.contains("first"))
        .unwrap();
    assert!(assignment.name_span.is_none());
    assert!(assignment.stmt_span.is_some());
    let call = row(&rows, "call", "print");
    assert_eq!(call.args, [Value::from("é")]);
    assert_eq!((call.line, call.column), (3, 1));
    assert_eq!(&source[call.start..call.end], call.text);
}

#[test]
fn comments_and_strings_do_not_create_calls() {
    let source = "# ghost()\ntext = 'phantom()'\nreal()\n";
    let rows = Python.extract(Path::new("service.py"), source).unwrap();
    let calls: Vec<_> = rows
        .iter()
        .filter(|r| r.kind == "call")
        .map(|r| r.name.as_str())
        .collect();
    assert_eq!(calls, ["real"]);
}

#[test]
fn literal_arguments_and_dotted_calls_keep_semantic_names() {
    let source = "class TestService:\n    def test_fetch(self):\n        client.fetch(True, False, None, 1_000, 2.5, 'a\\n\\t')\n";
    let rows = Python.extract(Path::new("service.py"), source).unwrap();
    let method = row(&rows, "method", "test_fetch");
    assert_eq!(method.extra.get("test"), Some(&Value::Bool(true)));
    let call = row(&rows, "call", "client.fetch");
    assert_eq!(call.extra.get("method"), Some(&Value::from("fetch")));
    assert_eq!(
        call.args,
        [
            Value::Bool(true),
            Value::Bool(false),
            Value::Null,
            Value::Num(1000.0),
            Value::Num(2.5),
            Value::from("a\n\t"),
        ]
    );
    let (a, b) = call.name_span.unwrap();
    assert_eq!(&source[a..b], "fetch");
    let spans = Python
        .extract_spans(Path::new("service.py"), source)
        .unwrap();
    assert!(spans.iter().all(|r| r.text.is_empty()));
    assert_eq!(spans.len(), rows.len());
}

#[test]
fn decorated_class_with_decorated_async_method_preserves_metadata_and_delete_span() {
    let source = "@register('service')\nclass Service(Base):\n    @classmethod\n    @trace\n    async def load(cls, key: str) -> dict:\n        return {}\n";
    Python.check(Path::new("service.py"), source).unwrap();
    let rows = Python.extract(Path::new("service.py"), source).unwrap();
    let class = row(&rows, "class", "Service");
    assert_eq!(
        class.extra.get("decorators"),
        Some(&Value::List(vec![Value::from("register('service')")]))
    );
    assert_eq!(
        class.extra.get("extends"),
        Some(&Value::List(vec![Value::from("Base")]))
    );
    let method = row(&rows, "method", "load");
    assert_eq!(
        method.extra.get("decorators"),
        Some(&Value::List(vec![
            Value::from("classmethod"),
            Value::from("trace")
        ]))
    );
    assert_eq!(method.extra.get("async"), Some(&Value::Bool(true)));
    assert_eq!(method.extra.get("returns"), Some(&Value::from("dict")));
    let (a, b) = method.stmt_span.unwrap();
    assert!(source[a..b].starts_with("@classmethod"));
}
