//! Rows for constructs added after the first version of each backend:
//! Python decorators / async / bases, Go struct fields and interface methods,
//! Rust macro_rules!, C# events / indexers / operators / destructors.

use std::path::Path;

use sqlang_core::{CodeNode, Language, Value};

fn rows(lang: &dyn Language, file: &str, src: &str) -> Vec<CodeNode> {
    lang.extract(Path::new(file), src).unwrap()
}

fn find<'a>(rows: &'a [CodeNode], kind: &str, name: &str) -> &'a CodeNode {
    rows.iter().find(|r| r.kind == kind && r.name == name).unwrap_or_else(|| panic!("missing {kind} {name}"))
}

fn list(items: &[&str]) -> Value {
    Value::List(items.iter().map(|s| Value::from(*s)).collect())
}

/// Delete the node's statement and check the file still parses.
fn delete_keeps_valid(lang: &dyn Language, file: &str, src: &str, node: &CodeNode) -> String {
    let (s, e) = node.stmt_span.unwrap_or_else(|| panic!("{} {} not deletable", node.kind, node.name));
    let after = format!("{}{}", &src[..s], &src[e..]);
    lang.check(Path::new(file), &after).unwrap_or_else(|err| panic!("broken after delete: {err}\n{after}"));
    after
}

// ---------- Python ----------

const PY: &str = "\
@pytest.mark.slow
@app.get(\"/u\")
async def handler(req) -> dict:
    return {}

class Repo(Base, Generic[T], metaclass=Meta):
    async def load(self):
        pass

def plain():
    pass
";

#[test]
fn python_decorators_async_returns() {
    let r = rows(&sqlang_lang_py::Python, "a.py", PY);
    let h = find(&r, "function", "handler");
    assert_eq!(h.extra["decorators"], list(&["pytest.mark.slow", "app.get(\"/u\")"]));
    assert_eq!(h.extra["async"], Value::Bool(true));
    assert_eq!(h.extra["returns"], Value::from("dict"));
    assert_eq!(find(&r, "method", "load").extra["async"], Value::Bool(true));
    let plain = find(&r, "function", "plain");
    assert!(!plain.extra.contains_key("async") && !plain.extra.contains_key("decorators"));
}

#[test]
fn python_class_bases_skip_keyword_arguments() {
    let r = rows(&sqlang_lang_py::Python, "a.py", PY);
    assert_eq!(find(&r, "class", "Repo").extra["extends"], list(&["Base", "Generic[T]"]));
}

#[test]
fn python_delete_decorated_function_removes_decorators() {
    let r = rows(&sqlang_lang_py::Python, "a.py", PY);
    let after = delete_keeps_valid(&sqlang_lang_py::Python, "a.py", PY, find(&r, "function", "handler"));
    assert!(!after.contains("@pytest") && !after.contains("handler"), "{after}");
}

// ---------- Go ----------

const GO: &str = "\
package p

type User struct {
\tID, Ref int
\tName string `json:\"name\"`
\tBase
}

type Store interface {
\tGet(id int) (*User, error)
\tClose()
}
";

#[test]
fn go_struct_fields_with_owner_type_and_tag() {
    let r = rows(&sqlang_lang_go::Go, "a.go", GO);
    let name = find(&r, "field", "Name");
    assert_eq!(name.extra["struct"], Value::from("User"));
    assert_eq!(name.extra["type"], Value::from("string"));
    assert_eq!(name.extra["tag"], Value::from("json:\"name\""), "only the outer backticks are stripped");
    assert!(name.stmt_span.is_some());
    // `ID, Ref int`: two rows, neither deletable on its own.
    assert!(find(&r, "field", "ID").stmt_span.is_none());
    assert!(find(&r, "field", "Ref").stmt_span.is_none());
    // Embedded `Base` has no field name: no row.
    assert!(!r.iter().any(|x| x.kind == "field" && x.name == "Base"));
}

#[test]
fn go_interface_methods() {
    let r = rows(&sqlang_lang_go::Go, "a.go", GO);
    let get = find(&r, "method", "Get");
    assert_eq!(get.extra["interface"], Value::from("Store"));
    assert_eq!(get.extra["returns"], Value::from("(*User, error)"));
    assert_eq!(get.args, vec![Value::from("id int")]);
    assert_eq!(find(&r, "method", "Close").category, sqlang_core::Category::Function);
}

#[test]
fn go_delete_field_and_interface_method_keep_file_valid() {
    let go = &sqlang_lang_go::Go;
    let r = rows(go, "a.go", GO);
    let after = delete_keeps_valid(go, "a.go", GO, find(&r, "field", "Name"));
    assert!(!after.contains("Name string"));
    let after = delete_keeps_valid(go, "a.go", GO, find(&r, "method", "Close"));
    assert!(!after.contains("Close()"));
}

// ---------- Rust ----------

const RS: &str = "\
#[macro_export]
macro_rules! square {
    ($x:expr) => { $x * $x };
    () => { 0 };
}

fn main() {}
";

#[test]
fn rust_macro_rules_definition() {
    let r = rows(&sqlang_lang_rust::Rust, "a.rs", RS);
    let m = find(&r, "macroDef", "square");
    assert_eq!(m.category, sqlang_core::Category::Function);
    assert_eq!(m.args, vec![Value::from("($x:expr)"), Value::from("()")]);
    assert_eq!(m.extra["attributes"], list(&["#[macro_export]"]));
    let after = delete_keeps_valid(&sqlang_lang_rust::Rust, "a.rs", RS, m);
    assert!(!after.contains("macro_export") && !after.contains("square"), "attributes go too:\n{after}");
}

// ---------- C# ----------

const CS: &str = "\
public class Money
{
    public event EventHandler Changed, Reset;
    public event EventHandler Custom { add {} remove {} }
    public int this[int i] => i;
    public static Money operator +(Money a, Money b) => a;
    public static implicit operator decimal(Money m) => 0;
    ~Money() {}
}
";

#[test]
fn csharp_events() {
    let r = rows(&sqlang_lang_csharp::CSharp, "A.cs", CS);
    for name in ["Changed", "Reset"] {
        let e = find(&r, "event", name);
        assert_eq!(e.extra["type"], Value::from("EventHandler"));
        assert!(e.stmt_span.is_none(), "one of two declarators");
    }
    assert!(find(&r, "event", "Custom").stmt_span.is_some());
}

#[test]
fn csharp_indexer_operators_destructor() {
    let r = rows(&sqlang_lang_csharp::CSharp, "A.cs", CS);
    let idx = find(&r, "indexer", "this");
    assert_eq!(idx.args, vec![Value::from("int i")]);
    assert!(idx.name_span.is_none());
    let plus = find(&r, "operator", "operator +");
    assert_eq!(plus.args.len(), 2);
    assert!(plus.name_span.is_none());
    assert_eq!(find(&r, "operator", "implicit operator decimal").args, vec![Value::from("Money m")]);
    assert_eq!(find(&r, "destructor", "Money").category, sqlang_core::Category::Function);
}

#[test]
fn csharp_delete_operator_keeps_file_valid() {
    let cs = &sqlang_lang_csharp::CSharp;
    let r = rows(cs, "A.cs", CS);
    let after = delete_keeps_valid(cs, "A.cs", CS, find(&r, "operator", "operator +"));
    assert!(!after.contains("operator +"));
}

#[test]
fn new_kinds_are_declared() {
    let cases: [(&dyn Language, &str, &str); 4] = [
        (&sqlang_lang_py::Python, "a.py", PY),
        (&sqlang_lang_go::Go, "a.go", GO),
        (&sqlang_lang_rust::Rust, "a.rs", RS),
        (&sqlang_lang_csharp::CSharp, "A.cs", CS),
    ];
    for (lang, file, src) in cases {
        for row in rows(lang, file, src) {
            let def = lang.kinds().iter().find(|k| k.name == row.kind);
            assert_eq!(def.map(|d| d.category), Some(row.category), "{} {}", lang.id(), row.kind);
        }
    }
}
