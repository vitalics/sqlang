//! End-to-end checks for list predicates and indexed projection.

mod common;

use common::{field, rows};
use sqlang_core::Value;

const FILE: &str = "'**/join/lib.test.mts'";

#[test]
fn in_and_not_in_lists_filter_calls() {
    let matching = rows(&format!(
        "SELECT call AS c (name) FROM {FILE} WHERE c.name IN ('add', 'ghost')"
    ));
    let names: Vec<_> = matching.iter().map(|row| field(row, "name")).collect();
    assert_eq!(names, [Value::from("add"), Value::from("ghost")]);

    let excluded = rows(&format!(
        "SELECT call AS c (name) FROM {FILE} WHERE c.name IN ('add', 'ghost') AND c.name NOT IN ('ghost')"
    ));
    assert_eq!(excluded.len(), 1);
    assert_eq!(field(&excluded[0], "name"), Value::from("add"));
}

#[test]
fn not_like_excludes_matching_names() {
    let result = rows(&format!(
        "SELECT call AS c (name) FROM {FILE} WHERE c.name IN ('add', 'expect') AND c.name NOT LIKE 'expect%'"
    ));
    assert_eq!(result.len(), 1);
    assert_eq!(field(&result[0], "name"), Value::from("add"));
}

#[test]
fn indexed_argument_projection_returns_only_requested_value() {
    let result = rows(&format!(
        "SELECT call AS c (name, args[0]) FROM {FILE} WHERE c.name = 'test' LIMIT 1"
    ));
    assert_eq!(result.len(), 1);
    assert_eq!(field(&result[0], "name"), Value::from("test"));
    assert_eq!(field(&result[0], "args.0"), Value::from("add"));
    assert_eq!(field(&result[0], "args.1"), Value::Null);
}

#[test]
fn name_prefilter_does_not_drop_other_or_branch() {
    let result = rows(&format!(
        "SELECT call AS c (name) FROM {FILE} WHERE c.name = 'absent' OR c.path LIKE '%lib.test.mts'"
    ));
    assert!(result.len() > 3, "path branch should retain every call");
    assert!(
        result
            .iter()
            .any(|row| field(row, "name") == Value::from("ghost"))
    );
}
