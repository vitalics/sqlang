//! `sqlang agents-md` and the coverage note in result headers.

mod common;
use std::process::Command;

fn sqlang(args: &[&str]) -> String {
    let o = Command::new(env!("CARGO_BIN_EXE_sqlang")).args(args).current_dir(common::examples()).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8(o.stdout).unwrap()
}

#[test]
fn agents_md_has_syntax_run_line_refactoring_and_permission() {
    let t = sqlang(&["agents-md"]);
    assert!(t.starts_with("## Code search and refactoring: sqlang"), "{t}");
    assert!(t.contains("`sqlang --compact \"<SQL>\"`"));
    assert!(t.contains("SELECT <entity>"), "query grammar");
    assert!(t.contains("UPDATE <entity>") && t.contains("RENAME"), "refactoring grammar");
    assert!(t.contains("\"allow\": [\"Bash(sqlang:*)\"]"), "permission snippet");
    assert!(t.contains("kind:") && t.contains("struct"), "kinds from the registry");
}

#[test]
fn coverage_note_reflects_the_filter_and_from() {
    let head = |q: &str| sqlang(&["--compact", q]).lines().next().unwrap().to_owned();
    let both = head("SELECT call AS c (line) WHERE c.name = 'test' OR c.extra.method = 'test'");
    assert!(both.contains("complete: direct calls and member calls (a.b.name), every file and language"), "{both}");
    let narrow = head("SELECT call AS c (line) FROM '*.ts' WHERE c.name = 'test' OR c.extra.method = 'test'");
    assert!(narrow.contains("files matching *.ts") && !narrow.contains("every file"), "never over-promise: {narrow}");
    let name_only = head("SELECT call AS c (line) WHERE c.name = 'test'");
    assert!(name_only.contains("member calls a.b.name are NOT included"), "{name_only}");
    let method_only = head("SELECT call AS c (line) WHERE c.extra.method = 'toBe'");
    assert!(method_only.contains("member calls by method name"), "{method_only}");
    let def = head("SELECT function AS f (line) WHERE f.name = 'helper'");
    assert!(def.contains("exact name match, every file and language"), "{def}");
    let none = head("SELECT call AS c (line) WHERE c.name LIKE 'te%'");
    assert!(!none.contains("complete") && !none.contains("exact"), "no claim without an equality: {none}");
}
