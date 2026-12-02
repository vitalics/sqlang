use std::path::Path;

use sqlang_core::{Category, Language, Value};
use sqlang_lang_py::Python;

#[test]
fn extracts_nested_python_definitions_calls_and_literals() {
    let source = "@trace\nclass Service(Base):\n    async def fetch(self, key: str):\n        result = client.get('item', 2, True, None, lambda x: x)\n        return result\n\ndef outer():\n    def inner():\n        return ping()\n    return inner()\n";
    let rows = Python.extract(Path::new("sample.py"), source).unwrap();
    let find = |kind: &str, name: &str| {
        rows.iter()
            .find(|r| r.kind == kind && r.name == name)
            .unwrap()
    };
    let class = find("class", "Service");
    assert_eq!(class.category, Category::Type);
    assert_eq!(class.line, 2);
    assert_eq!(
        find("method", "fetch").args,
        ["self".into(), "key: str".into()]
    );
    assert_eq!(find("function", "inner").line, 8);
    assert_eq!(find("variable", "result").category, Category::Variable);
    let call = find("call", "client.get");
    assert_eq!(
        call.args,
        [
            Value::from("item"),
            Value::Num(2.0),
            Value::Bool(true),
            Value::Null,
            Value::from("<fn>")
        ]
    );
    assert_eq!(find("call", "ping").text, "ping()");
    assert_eq!(find("lambda", "<anonymous>").category, Category::Function);
    assert!(rows.iter().all(|r| r.text == source[r.start..r.end]));
}

#[test]
fn reports_python_syntax_errors_and_extracts_spans() {
    assert!(
        Python
            .extract(Path::new("bad.py"), "def broken(:\n")
            .is_err()
    );
    let source = "def hello(name):\n    print(name)\n";
    let rows = Python.extract_spans(Path::new("stub.pyi"), source).unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r.text.is_empty() && r.end > r.start));
}
