//! End-to-end: entities, WHERE, ORDER BY, LIMIT on examples/js/source.test.ts.

mod common;
use common::{field, rows, run};
use sqlang_core::Value;

#[test]
fn spec_example_returns_the_test_block() {
    let r = rows("SELECT functionDefinition as fn FROM '*.test.ts' WHERE fn.args[0] === 'simple test' LIMIT 1");
    assert_eq!(r.len(), 1);
    assert_eq!(field(&r[0], "text"), Value::from("test('simple test', (arg) => {expect(arg).toBeDefined()})"));
    assert_eq!(field(&r[0], "path"), Value::from("js/source.test.ts"));
}

#[test]
fn call_entity_matches_calls_only() {
    let out = run("SELECT call AS c FROM 'source.test.ts'");
    assert!(out.rows.iter().all(|r| r.category == sqlang_core::Category::Call));
    let names: Vec<_> = out.rows.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(
        names,
        ["test", "expect(arg).toBeDefined", "expect", "test", "expect(1 + 1).toBe", "expect", "describe", "register"]
    );
}

#[test]
fn function_entity_gets_names_and_params() {
    let out = run("SELECT function AS f FROM 'source.test.ts' WHERE f.name = 'helper'");
    assert_eq!(out.rows[0].args, vec![Value::from("a: number"), Value::from("b: number")]);
}

#[test]
fn arrow_function_named_after_variable() {
    let out = run("SELECT arrow AS f FROM 'source.test.ts' WHERE f.name = 'double'");
    assert_eq!(out.rows.len(), 1);
}

#[test]
fn like_and() {
    let out = run("SELECT call AS c FROM '*.test.ts' WHERE c.name = 'test' AND c.args[0] LIKE '%test'");
    let first: Vec<_> = out.rows.iter().map(|r| r.args[0].clone()).collect();
    assert_eq!(first, [Value::from("simple test"), Value::from("another test")]);
}

#[test]
fn or_not_and_parentheses() {
    let out = run("SELECT * AS x FROM 'source.test.ts' WHERE (x.kind = 'class' OR x.kind = 'variable') AND NOT x.name = 'nope'");
    assert_eq!(out.rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["double", "<anonymous>"]);
}

#[test]
fn order_by_desc_with_limit() {
    let out = run("SELECT call AS c FROM '*.test.ts' WHERE c.name == 'test' ORDER BY c.line DESC LIMIT 1");
    assert_eq!(out.rows[0].args[0], Value::from("another test"));
}

#[test]
fn glob_without_match_returns_nothing() {
    assert!(run("SELECT call FROM '*.py'").rows.is_empty());
}

#[test]
fn unknown_identifier_in_where_is_an_error() {
    let reg = sqlang_core::Registry::new().register(sqlang_lang_js::JavaScript);
    let e = sqlang_core::execute("SELECT call AS c FROM 'source.test.ts' WHERE x.name = 'a'", &reg, &common::examples()).unwrap_err();
    assert!(e.to_string().contains("unknown identifier 'x'"), "{e}");
}

#[test]
fn callback_args_are_collapsed() {
    let out = run("SELECT call AS c FROM 'source.test.ts' WHERE c.name = 'test' LIMIT 1");
    assert_eq!(out.rows[0].args, [Value::from("simple test"), Value::from("<fn>")]);
    let out = run("SELECT call AS c FROM 'source.test.ts' WHERE c.name = 'describe'");
    assert_eq!(out.rows[0].args[1], Value::from("<fn>"), "function expression too");
    // `text` still has the full code.
    assert!(out.rows[0].text.contains("register(class {}"));
}

#[test]
fn literal_and_other_args() {
    let out = run("SELECT call AS c FROM 'source.test.ts' WHERE c.name = 'register'");
    assert_eq!(
        out.rows[0].args,
        [Value::from("<class>"), Value::Num(42.0), Value::from("tpl"), Value::from("{ a: 1 }")]
    );
}

#[test]
fn query_by_placeholder() {
    let out = run("SELECT call AS c FROM 'source.test.ts' WHERE c.args[1] = '<fn>'");
    let names: Vec<_> = out.rows.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["test", "test", "describe"]);
}
