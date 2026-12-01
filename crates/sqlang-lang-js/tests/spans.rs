//! name_span / stmt_span: what UPDATE ... SET name and DELETE operate on.

use std::path::Path;

use sqlang_core::{CodeNode, Language};
use sqlang_lang_js::JavaScript;

const SRC: &str = "\
export function add(a, b) { return a + b }
const mul = (a, b) => a * b;
let x = 1, y = 2;
foo();
bar()
class K { static async m() {} }
export default class D {}
interface I {}
run(function () {}, () => 1);
";

fn rows() -> Vec<CodeNode> {
    JavaScript.extract(Path::new("a.ts"), SRC).unwrap()
}

fn find<'a>(rows: &'a [CodeNode], kind: &str, name: &str) -> &'a CodeNode {
    rows.iter().find(|r| r.kind == kind && r.name == name).unwrap_or_else(|| panic!("{kind} {name}"))
}

fn slice(span: Option<(usize, usize)>) -> Option<&'static str> {
    span.map(|(s, e)| &SRC[s..e])
}

#[test]
fn name_spans() {
    let r = rows();
    assert_eq!(slice(find(&r, "function", "add").name_span), Some("add"));
    assert_eq!(slice(find(&r, "arrow", "mul").name_span), Some("mul"), "arrow named by its variable");
    assert_eq!(slice(find(&r, "method", "m").name_span), Some("m"));
    assert_eq!(slice(find(&r, "call", "foo").name_span), Some("foo"));
    assert_eq!(slice(find(&r, "class", "K").name_span), Some("K"));
    assert_eq!(slice(find(&r, "interface", "I").name_span), Some("I"));
    assert_eq!(find(&r, "function", "<anonymous>").name_span, None);
}

#[test]
fn stmt_spans_cover_wrappers() {
    let r = rows();
    assert_eq!(slice(find(&r, "function", "add").stmt_span), Some("export function add(a, b) { return a + b }"));
    assert_eq!(slice(find(&r, "variable", "mul").stmt_span), Some("const mul = (a, b) => a * b;"));
    assert_eq!(slice(find(&r, "arrow", "mul").stmt_span), Some("const mul = (a, b) => a * b;"));
    assert_eq!(slice(find(&r, "call", "foo").stmt_span), Some("foo();"));
    assert_eq!(slice(find(&r, "call", "bar").stmt_span), Some("bar()"), "no semicolon: the call is the statement");
    assert_eq!(slice(find(&r, "method", "m").stmt_span), Some("static async m() {}"));
    assert_eq!(slice(find(&r, "class", "D").stmt_span), Some("export default class D {}"));
    assert_eq!(slice(find(&r, "interface", "I").stmt_span), Some("interface I {}"));
}

#[test]
fn not_standalone_means_no_stmt_span() {
    let r = rows();
    // One of two declarators: deleting it alone needs comma surgery.
    assert_eq!(find(&r, "variable", "x").stmt_span, None);
    // Callbacks passed as arguments.
    assert_eq!(find(&r, "function", "<anonymous>").stmt_span, None);
    assert_eq!(find(&r, "arrow", "<anonymous>").stmt_span, None);
}
