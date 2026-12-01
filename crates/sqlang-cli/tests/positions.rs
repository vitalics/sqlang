//! line / column / endLine / endColumn: 1-based, columns in chars, end exclusive.

mod common;
use common::run;

#[test]
fn single_line_call() {
    // line 2: test('simple test', (arg) => {expect(arg).toBeDefined()})
    //                                       ^ col 31     ^ col 42 (exclusive)
    let out = run("SELECT call AS c FROM '*.test.ts' WHERE c.name = 'expect' AND c.line = 2");
    let r = &out.rows[0];
    assert_eq!((r.line, r.column, r.end_line, r.end_column), (2, 31, 2, 42));
}

#[test]
fn multi_line_block() {
    let out = run("SELECT call AS c FROM '*.test.ts' WHERE c.args[0] = 'another test'");
    let r = &out.rows[0];
    assert_eq!((r.line, r.column, r.end_line, r.end_column), (4, 1, 6, 3));
}

#[test]
fn positions_usable_in_where() {
    let out = run("SELECT call AS c FROM '*.test.ts' WHERE c.column > 1 AND c.endLine <= 2");
    assert!(out.rows.iter().all(|r| r.column > 1 && r.end_line <= 2));
    assert!(!out.rows.is_empty());
}
