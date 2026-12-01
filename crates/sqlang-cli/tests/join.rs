//! JOIN on examples/js/join: lib.ts (add, unused, mul) and lib.test.ts
//! (tests for add, mul, and a call to an undefined `ghost`).

mod common;
use common::{field, rows, run};
use sqlang_core::Value;

const LIB: &str = "'**/join/lib.mts'";
const TESTS: &str = "'**/join/lib.test.mts'";

/// `(alias.name, ...)` per row, `"NULL"` for an unmatched side.
fn pairs(q: &str, aliases: &[&str]) -> Vec<Vec<String>> {
    rows(q)
        .iter()
        .map(|r| {
            aliases
                .iter()
                .map(|a| match field(r, &format!("{a}.name")) {
                    Value::Str(s) => s,
                    _ => "NULL".to_owned(),
                })
                .collect()
        })
        .collect()
}

#[test]
fn inner_join_tests_to_definitions() {
    let q = format!(
        "SELECT call AS t (t.name, f.name) FROM {TESTS} \
         INNER JOIN function AS f IN {LIB} ON t.args[0] = f.name WHERE t.name = 'test'"
    );
    assert_eq!(pairs(&q, &["t", "f"]), [["test", "add"], ["test", "mul"]]);
}

#[test]
fn plain_join_keyword_is_inner() {
    let q = format!("SELECT call AS c FROM {TESTS} JOIN function AS f IN {LIB} ON c.name = f.name");
    assert_eq!(pairs(&q, &["c", "f"]), [["add", "add"], ["mul", "mul"]]);
}

#[test]
fn left_outer_join_keeps_unmatched_left_rows() {
    let q = format!(
        "SELECT call AS c FROM {TESTS} LEFT OUTER JOIN function AS f IN {LIB} ON c.name = f.name \
         WHERE c.name != 'test' AND c.name != 'expect' AND NOT c.name LIKE 'expect(%'"
    );
    assert_eq!(pairs(&q, &["c", "f"]), [["add", "add"], ["mul", "mul"], ["ghost", "NULL"]]);
}

#[test]
fn dead_code_via_left_join_is_null() {
    let q = format!(
        "SELECT function AS f (name) FROM {LIB} LEFT JOIN call AS c IN {TESTS} ON c.name = f.name WHERE c IS NULL"
    );
    let names: Vec<_> = rows(&q).iter().map(|r| field(r, "f.name")).collect();
    assert_eq!(names, [Value::from("unused")]);
}

#[test]
fn right_outer_join_keeps_unmatched_right_rows() {
    let q = format!("SELECT call AS c FROM {TESTS} RIGHT JOIN function AS f IN {LIB} ON c.name = f.name");
    assert_eq!(pairs(&q, &["c", "f"]), [["add", "add"], ["mul", "mul"], ["NULL", "unused"]]);
}

#[test]
fn full_outer_join_keeps_both() {
    let q = format!(
        "SELECT call AS c FROM {TESTS} FULL OUTER JOIN function AS f IN {LIB} ON c.name = f.name \
         WHERE c IS NULL OR c.name = 'ghost'"
    );
    assert_eq!(pairs(&q, &["c", "f"]), [["ghost", "NULL"], ["NULL", "unused"]]);
}

#[test]
fn non_equality_on_uses_nested_loop() {
    // LIKE in ON: no hash key, still correct.
    let q = format!("SELECT call AS t FROM {TESTS} JOIN function AS f IN {LIB} ON t.args[0] LIKE f.name AND t.name = 'test'");
    assert_eq!(pairs(&q, &["t", "f"]), [["test", "add"], ["test", "mul"]]);
}

#[test]
fn where_on_null_extended_side_is_not_pushed_down() {
    // `f.name = 'add'` must filter AFTER the LEFT join; pushing it into the
    // f scan would turn non-matching rows into NULL rows instead of dropping them.
    let q = format!("SELECT call AS c FROM {TESTS} LEFT JOIN function AS f IN {LIB} ON c.name = f.name WHERE f.name = 'add'");
    assert_eq!(pairs(&q, &["c", "f"]), [["add", "add"]]);
}

#[test]
fn join_without_in_reuses_from_globs() {
    let q = "SELECT function AS a FROM '**/join/lib.mts' JOIN variable AS v ON v.name = a.name";
    assert_eq!(pairs(q, &["a", "v"]), [["mul", "mul"]]);
}

#[test]
fn projection_per_alias_and_whole_side() {
    let q = format!("SELECT call AS c (c.name, f.path, f.line) FROM {TESTS} JOIN function AS f IN {LIB} ON c.name = f.name LIMIT 1");
    let r = &rows(&q)[0];
    assert_eq!(field(r, "c.name"), Value::from("add"));
    assert_eq!(field(r, "f.path"), Value::from("js/join/lib.mts"));
    assert_eq!(field(r, "f.line"), Value::Num(1.0));
    assert_eq!(field(r, "f.text"), Value::Null, "not selected");

    let q = format!("SELECT call AS c (f) FROM {TESTS} JOIN function AS f IN {LIB} ON c.name = f.name LIMIT 1");
    let r = &rows(&q)[0];
    assert_eq!(field(r, "c"), Value::Null, "c not selected");
    assert_eq!(field(r, "f.name"), Value::from("add"));
}

#[test]
fn order_by_and_limit_apply_to_joined_rows() {
    let q = format!("SELECT call AS c FROM {TESTS} JOIN function AS f IN {LIB} ON c.name = f.name ORDER BY f.line DESC LIMIT 1");
    assert_eq!(pairs(&q, &["c", "f"]), [["mul", "mul"]]);
    assert_eq!(run(&q).len(), 1);
}

#[test]
fn three_way_join() {
    let q = format!(
        "SELECT function AS f FROM {LIB} JOIN call AS c IN {TESTS} ON c.name = f.name \
         JOIN call AS t IN {TESTS} ON t.args[0] = f.name AND t.name = 'test'"
    );
    assert_eq!(pairs(&q, &["f", "c", "t"]), [["add", "add", "test"], ["mul", "mul", "test"]]);
}

#[test]
fn join_errors() {
    use sqlang_core::parse;
    let e = parse("SELECT call AS c FROM '*' JOIN function AS c ON c.name = c.name").unwrap_err();
    assert!(e.to_string().contains("duplicate alias 'c'"), "{e}");
    let e = parse("SELECT call AS c FROM '*' JOIN function AS f").unwrap_err();
    assert!(e.to_string().contains("expected ON"), "{e}");
    let e = parse("SELECT call AS c (f.nope) FROM '*' JOIN function AS f ON c.name = f.name").unwrap_err();
    assert!(e.to_string().contains("unknown field 'f.nope'"), "{e}");
    let e = parse("SELECT call AS c FROM '*' LEFT function AS f ON c.name = f.name").unwrap_err();
    assert!(e.to_string().contains("expected JOIN"), "{e}");
}

#[test]
fn is_null_and_is_not_null() {
    // One-argument calls: expect(...) and .toBe(...) three times each.
    // test(name, fn) and add(1, 2) have two; ghost() has none.
    let n = rows("SELECT call AS c FROM '**/join/lib.test.mts' WHERE c.args[0] IS NOT NULL AND c.args[1] IS NULL").len();
    assert_eq!(n, 6);
}
