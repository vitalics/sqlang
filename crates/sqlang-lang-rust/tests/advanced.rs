use std::path::Path;

use sqlang_core::{Language, Value};
use sqlang_lang_rust::Rust;

#[test]
fn macro_rules_preserves_repeated_patterns_as_separate_arguments() {
    let source = "macro_rules! repeat {\n ($x:expr) => { $x };\n ($x:expr) => { ($x) };\n}\nfn main() { repeat!(1); }\n";
    Rust.check(Path::new("a.rs"), source).unwrap();
    let rows = Rust.extract(Path::new("a.rs"), source).unwrap();
    let definition = rows
        .iter()
        .find(|r| r.kind == "macroDef" && r.name == "repeat")
        .unwrap();
    assert_eq!(
        definition.args,
        [Value::from("($x:expr)"), Value::from("($x:expr)")]
    );
    let invocation = rows
        .iter()
        .find(|r| r.kind == "macro" && r.name == "repeat")
        .unwrap();
    assert_eq!(invocation.text, "repeat!(1)");
}

fn row<'a>(rows: &'a [sqlang_core::CodeNode], kind: &str, name: &str) -> &'a sqlang_core::CodeNode {
    rows.iter()
        .find(|r| r.kind == kind && r.name == name)
        .unwrap_or_else(|| panic!("missing {kind} {name}"))
}

#[test]
fn covers_declared_types_modules_bindings_and_macro_calls() {
    let source = r#"use std::fmt::{Debug, Display};
pub use crate::api::*;
mod nested { pub const VALUE: i32 = 1; }
pub trait Render { fn render(&self); }
pub enum State { Ready }
pub union Bits { integer: i32, float: f32 }
pub type Id<T> = Option<T>;
pub static FLAG: bool = true;
pub const LIMIT: u32 = 3;

#[test]
fn checks() { assert_eq!(compute(1), 2); }
impl Render for State {
    fn render(&self) { println!("ready"); }
}
"#;
    Rust.check(Path::new("lib.rs"), source).unwrap();
    let rows = Rust.extract(Path::new("lib.rs"), source).unwrap();
    for (kind, name) in [
        ("module", "nested"),
        ("trait", "Render"),
        ("enum", "State"),
        ("union", "Bits"),
        ("typeAlias", "Id"),
        ("static", "FLAG"),
        ("constant", "LIMIT"),
        ("macro", "assert_eq"),
        ("macro", "println"),
        ("import", "Debug"),
        ("import", "Display"),
        ("export", "*"),
    ] {
        row(&rows, kind, name);
    }
    assert!(!row(&rows, "typeAlias", "Id").generics.is_empty());
    assert_eq!(
        row(&rows, "impl", "State").extra.get("trait"),
        Some(&Value::from("Render"))
    );
    assert_eq!(
        row(&rows, "function", "checks").extra.get("test"),
        Some(&Value::Bool(true))
    );
    assert!(rows.iter().any(|r| r.kind == "call"
        && r.name == "compute"
        && r.extra.get("inMacro") == Some(&Value::Bool(true))));
    assert!(
        rows.iter()
            .all(|r| Rust.kinds().iter().any(|k| k.name == r.kind))
    );
}

#[test]
fn function_modifiers_returns_and_attributes_have_edit_spans() {
    let source = r#"#[cfg(test)]
#[inline(always)]
pub async fn fetch<T: Clone>(item: T) -> Option<T> { Some(item) }
"#;
    let rows = Rust.extract(Path::new("lib.rs"), source).unwrap();
    let function = row(&rows, "function", "fetch");
    assert_eq!(function.extra.get("async"), Some(&Value::Bool(true)));
    assert!(function.extra.contains_key("returns"));
    assert!(!function.generics.is_empty());
    let (start, end) = function.stmt_span.unwrap();
    assert!(source[start..end].starts_with("#[cfg(test)]"));
    assert!(
        !function.extra.contains_key("test"),
        "cfg(test) is not a test function"
    );
}

#[test]
fn call_name_spans_preserve_receivers_and_invalid_files_stay_readable() {
    let source = "fn run(store: Store) { store.read(1); Type::make(); }\nfn broken( {\n";
    assert!(Rust.check(Path::new("lib.rs"), source).is_err());
    let rows = Rust.extract(Path::new("lib.rs"), source).unwrap();
    let method = row(&rows, "call", "store.read");
    let scoped = row(&rows, "call", "Type::make");
    let (a, b) = method.name_span.unwrap();
    assert_eq!(&source[a..b], "read");
    let (a, b) = scoped.name_span.unwrap();
    assert_eq!(&source[a..b], "make");
    assert!(method.stmt_span.is_some());
}
