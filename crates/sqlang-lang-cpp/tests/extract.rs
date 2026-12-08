use std::path::Path;

use sqlang_core::{Language, Value};
use sqlang_lang_cpp::Cpp;

fn row<'a>(rows: &'a [sqlang_core::CodeNode], kind: &str, name: &str) -> &'a sqlang_core::CodeNode {
    rows.iter()
        .find(|r| r.kind == kind && r.name == name)
        .unwrap_or_else(|| {
            panic!(
                "missing {kind} {name}; got {:?}",
                rows.iter()
                    .map(|r| (r.kind, r.name.as_str()))
                    .collect::<Vec<_>>()
            )
        })
}

#[test]
fn extracts_cpp_types_functions_calls_and_generics() {
    let source = r#"#include <memory>
namespace demo {
using Size = unsigned long;
template <typename T>
class Base { public: virtual ~Base() {} };
template <typename T>
class Box : public Base<T> {
    T value;
public:
    Box(T value) : value(value) {}
    ~Box() {}
    T get() const { return value; }
    void declared_method();
    bool operator==(const Box& other) { return value == other.value; }
};
int declared(int value);
template <typename T>
T target(T value) {
    auto identity = [](T x) { return x; };
    Box<T> box{value};
    obj.svc.old_name(value);
    return convert<int>(identity(value));
}
}
"#;
    Cpp.check(Path::new("a.cpp"), source).unwrap();
    let rows = Cpp.extract(Path::new("a.cpp"), source).unwrap();
    row(&rows, "namespace", "demo");
    row(&rows, "typeAlias", "Size");
    assert_eq!(row(&rows, "class", "Base").generics, ["typename T"]);
    let class = row(&rows, "class", "Box");
    assert_eq!(class.generics, ["typename T"]);
    assert!(class.extra.contains_key("base"));
    row(&rows, "constructor", "Box");
    row(&rows, "destructor", "~Box");
    row(&rows, "method", "get");
    row(&rows, "method", "declared_method");
    assert_eq!(
        row(&rows, "function", "declared").args,
        [Value::from("int value")]
    );
    row(&rows, "operator", "operator==");
    row(&rows, "field", "value");
    assert_eq!(row(&rows, "function", "target").generics, ["typename T"]);
    assert!(rows.iter().any(|r| r.kind == "lambda"));
    row(&rows, "variable", "identity");
    row(&rows, "variable", "box");
    let call = row(&rows, "call", "obj.svc.old_name");
    let (a, b) = call.name_span.unwrap();
    assert_eq!(&source[a..b], "old_name");
    assert_eq!(call.extra.get("method"), Some(&Value::from("old_name")));
    assert_eq!(row(&rows, "call", "convert<int>").generics, ["int"]);
    assert_eq!(
        row(&rows, "import", "memory").extra.get("system"),
        Some(&Value::Bool(true))
    );
    assert!(rows.iter().all(|r| r.text == source[r.start..r.end]));
    assert!(rows.iter().all(|r| {
        Cpp.kinds()
            .iter()
            .any(|k| k.name == r.kind && k.category == r.category)
    }));
}

#[test]
fn matches_system_cpp_headers() {
    assert!(Cpp.matches_path(Path::new("usr/include/c++/v1/vector")));
    assert!(Cpp.matches_path(Path::new("usr/include/c++/v1/__memory/shared_ptr.h")));
    assert!(!Cpp.matches_path(Path::new("usr/include/stdio.h")));
}

#[test]
fn literals_new_struct_union_enum_and_spans() {
    let source = r#"struct Pair { int left, right; };
union Number { int i; double d; };
enum State { Ready };
typedef Pair PairAlias;
void run() {
    auto p = new Pair{1, 2};
    check(true, false, nullptr, 42);
}
"#;
    let rows = Cpp.extract(Path::new("a.cpp"), source).unwrap();
    row(&rows, "struct", "Pair");
    row(&rows, "union", "Number");
    row(&rows, "enum", "State");
    row(&rows, "typeAlias", "PairAlias");
    assert!(row(&rows, "field", "left").stmt_span.is_none());
    assert_eq!(row(&rows, "new", "Pair").name_span, None);
    assert_eq!(
        row(&rows, "call", "check").args,
        [
            Value::Bool(true),
            Value::Bool(false),
            Value::Null,
            Value::Num(42.0)
        ]
    );
    assert!(
        Cpp.extract_spans(Path::new("a.cpp"), source)
            .unwrap()
            .iter()
            .all(|r| r.text.is_empty())
    );
    assert!(
        Cpp.check(Path::new("bad.cpp"), "class Broken { void f( };")
            .is_err()
    );
}
