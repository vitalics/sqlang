use std::path::PathBuf;

use sqlang_core::{Registry, Value, execute};
use sqlang_lang_js::JavaScript;

fn run(q: &str) -> Vec<sqlang_core::CodeNode> {
    let cwd = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let out = execute(q, &Registry::new().register(JavaScript), &cwd).unwrap();
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    out.rows
}

#[test]
fn example_query_from_spec() {
    let rows = run("SELECT functionDefenition as fn FROM '*.test.ts' WHERE fn.args[0] === 'simple test' LIMIT 1");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].text, "test('simple test', (arg) => {expect(arg).toBeDefined()})");
    assert_eq!(rows[0].line, 2);
}

#[test]
fn like_and() {
    let rows = run("SELECT call AS c FROM '*.test.ts' WHERE c.name = 'test' AND c.args[0] LIKE '%test'");
    let names: Vec<_> = rows.iter().map(|r| r.args[0].clone()).collect();
    assert_eq!(names, vec![Value::from("simple test"), Value::from("another test")]);
}

#[test]
fn function_by_name_params() {
    let rows = run("SELECT function AS f FROM '*.ts' WHERE f.name === 'helper'");
    assert_eq!(rows[0].args, vec![Value::from("a: number"), Value::from("b: number")]);
}

#[test]
fn arrow_gets_variable_name() {
    let rows = run("SELECT function AS f FROM '*.ts' WHERE f.name === 'double' AND f.extra.arrow");
    assert_eq!(rows.len(), 1);
}

#[test]
fn order_by_desc() {
    let rows = run("SELECT call AS c FROM '*.test.ts' WHERE c.name == 'test' ORDER BY c.line DESC LIMIT 1");
    assert_eq!(rows[0].args[0], Value::from("another test"));
}

#[test]
fn syntax_error_is_readable() {
    let err = sqlang_core::parse("SELECT call FROM").unwrap_err();
    assert!(err.to_string().contains("expected string"), "{err}");
}

#[test]
fn line_and_column() {
    // `expect(arg)` inside the first test: line 2, column 31.
    let rows = run("SELECT call AS c FROM '*.test.ts' WHERE c.name = 'expect' AND c.line = 2");
    assert_eq!((rows[0].line, rows[0].column), (2, 31));
    assert_eq!((rows[0].end_line, rows[0].end_column), (2, 42));
}

#[test]
fn file_metadata() {
    let rows = run("SELECT class AS x FROM '*.ts' WHERE x.meta.path LIKE '%source.test.ts' AND x.meta.modified > '2000-01-01' LIMIT 1");
    assert!(rows.is_empty(), "example file has no classes");
    let rows = run("SELECT call AS c FROM '*.ts' WHERE c.meta.path = 'source.test.ts' AND c.meta.size > 0 LIMIT 1");
    let meta = &rows[0].meta;
    assert!(matches!(&meta["modified"], Value::Str(s) if s.ends_with('Z')));
    #[cfg(unix)]
    assert!(matches!(&meta["rights"], Value::Str(s) if s.len() == 9 && s.starts_with("rw")));
}

#[test]
fn mcp_stdio_roundtrip() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let examples = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let mut child = Command::new(env!("CARGO_BIN_EXE_sqlang"))
        .arg("mcp")
        .current_dir(&examples)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let input = [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"query","arguments":{"sql":"SELECT call AS c FROM '*.test.ts' WHERE c.args[0] = 'simple test'","include_text":false}}}"#,
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"query","arguments":{"sql":"SELECT"}}}"#,
    ];
    child.stdin.take().unwrap().write_all((input.join("\n") + "\n").as_bytes()).unwrap();
    let out = String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap();
    let lines: Vec<serde_json::Value> = out.lines().map(|l| serde_json::from_str(l).unwrap()).collect();

    assert_eq!(lines.len(), 4, "notification must not get a response");
    assert_eq!(lines[0]["result"]["serverInfo"]["name"], "sqlang");
    assert_eq!(lines[1]["result"]["tools"][0]["name"], "query");
    let res = &lines[2]["result"]["structuredContent"];
    assert_eq!(res["count"], 1);
    assert_eq!(res["rows"][0]["line"], 2);
    assert!(res["rows"][0].get("text").is_none());
    assert_eq!(lines[3]["result"]["isError"], true);
}
