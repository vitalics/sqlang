//! EXPLAIN / EXPLAIN ANALYZE: plan lines and actual counters.

mod common;
use common::examples;
use sqlang_core::{Options, Registry, parse_statement};

fn explain(sql: &str) -> String {
    let reg = Registry::new().register(sqlang_lang_js::JavaScript).register(sqlang_lang_rust::Rust);
    let sqlang_core::Statement::Explain { query, analyze } = parse_statement(sql).unwrap() else { panic!("not EXPLAIN") };
    sqlang_core::explain(&query, analyze, &reg, &Options::new(&examples())).unwrap()
}

#[test]
fn plan_shows_prefilter_limit_and_fields() {
    let t = explain("EXPLAIN SELECT function AS f (path, line) FROM 'source.test.ts' WHERE f.name = 'helper' LIMIT 1");
    assert!(t.contains("entity:    function → categories [function]"), "{t}");
    assert!(t.contains("'source.test.ts' (file name, any directory)"), "{t}");
    assert!(t.contains("prefilter: name in ['helper']"), "{t}");
    assert!(t.contains("limit:     1; scanning stops once 1 rows are found"), "{t}");
    assert!(t.contains("fields:    (path, line)"), "{t}");
    assert!(!t.contains("actual"), "plain EXPLAIN does not run the query");
}

#[test]
fn plan_explains_missing_prefilter_text_reads_and_sorted_limit() {
    let t = explain("EXPLAIN SELECT call AS c FROM 'js/*.ts' WHERE c.text LIKE '%x%' ORDER BY c.line DESC LIMIT 2");
    assert!(t.contains("prefilter: none"), "{t}");
    assert!(t.contains("(reads `text`"), "{t}");
    assert!(t.contains("'js/*.ts' (path from cwd)"), "{t}");
    assert!(t.contains("order by:  c.line DESC"), "{t}");
    assert!(t.contains("applied after all rows are collected"), "{t}");
}

#[test]
fn plan_for_a_kind_names_the_languages_that_have_it() {
    let t = explain("EXPLAIN SELECT struct FROM '*.ts'");
    assert!(t.contains("kind 'struct' (only rust"), "{t}");
}

#[test]
fn analyze_counts_files_and_rows() {
    let t = explain("EXPLAIN ANALYZE SELECT function AS f FROM '*.ts' WHERE f.name = 'helper'");
    assert!(t.contains("actual:"), "{t}");
    assert!(t.contains("skipped by prefilter"), "{t}");
    assert!(t.contains("→ 1 pass WHERE → 1 returned"), "{t}");
    assert!(t.contains("time:      walk"), "{t}");
}

#[test]
fn analyze_empty_result_gets_a_hint() {
    let t = explain("EXPLAIN ANALYZE SELECT function AS f FROM '*.ts' WHERE f.name = 'zz_nothing'");
    assert!(t.contains("0 returned") && t.contains("hint:"), "{t}");
}

#[test]
fn join_plan_shows_strategy_pushdown_and_actual_join_step() {
    let t = explain(
        "EXPLAIN ANALYZE SELECT call AS c FROM '**/join/lib.test.mts' LEFT JOIN function AS f IN '**/join/lib.mts' ON c.name = f.name WHERE f IS NULL AND c.name != 'test'",
    );
    assert!(t.contains("hash join on c.name = f.name"), "{t}");
    assert!(t.contains("pushdown:  c: c.name != 'test'"), "{t}");
    assert!(t.contains("pushdown:  f: none"), "LEFT JOIN side can be NULL: {t}");
    assert!(t.contains("where:     f IS NULL AND"), "{t}");
    assert!(t.contains("join f: hash,"), "{t}");
    let nested = explain("EXPLAIN SELECT call AS c FROM '*.mts' JOIN function AS f ON c.args[0] LIKE f.name");
    assert!(nested.contains("nested loop"), "{nested}");
}

#[test]
fn explain_rejects_write_statements_and_is_not_a_row_query() {
    let e = parse_statement("EXPLAIN DELETE call FROM '*'").unwrap_err().to_string();
    assert!(e.contains("SELECT after EXPLAIN"), "{e}");
    let e = sqlang_core::parse("EXPLAIN SELECT call FROM '*'").unwrap_err().to_string();
    assert!(e.contains("EXPLAIN is not a row query"), "{e}");
}

#[test]
fn cli_and_mcp_run_explain() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_sqlang"))
        .arg("EXPLAIN ANALYZE SELECT call AS c FROM 'source.test.ts' WHERE c.name = 'test'")
        .current_dir(examples())
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success() && text.contains("→ 2 returned"), "{text}");

    use std::io::Write;
    let req = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"query","arguments":{
        "sql": "EXPLAIN SELECT call AS c FROM 'source.test.ts'"}}});
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_sqlang"))
        .arg("mcp")
        .current_dir(examples())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(format!("{req}\n").as_bytes()).unwrap();
    let resp = String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap();
    let v: serde_json::Value = serde_json::from_str(resp.lines().next().unwrap()).unwrap();
    let text = v["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("SELECT call AS c\n  entity:"), "{text}");
}
