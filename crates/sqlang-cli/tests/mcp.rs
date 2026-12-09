//! MCP server over stdio: spawn the real binary and talk JSON-RPC.

mod common;
use std::io::Write;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

/// Send requests (one per line), return parsed responses.
fn session(requests: &[Value]) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_sqlang"))
        .arg("mcp")
        .current_dir(common::examples())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let input: String = requests.iter().map(|r| r.to_string() + "\n").collect();
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    let out = String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap();
    out.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

fn call(id: u32, args: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"query","arguments":args}})
}

#[test]
fn handshake_and_tool_list() {
    let r = session(&[
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":3,"method":"ping"}),
    ]);
    assert_eq!(r.len(), 3, "notifications get no response");
    assert_eq!(r[0]["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(r[0]["result"]["serverInfo"]["name"], "sqlang");
    assert_eq!(r[1]["result"]["tools"][0]["name"], "query");
    assert_eq!(r[1]["result"]["tools"][0]["annotations"]["readOnlyHint"], true);
    assert_eq!(r[2]["result"], json!({}));
}

#[test]
fn query_default_fields_no_meta() {
    let r = session(&[call(1, json!({"sql":"SELECT call AS c FROM '*.test.ts' WHERE c.args[0] = 'simple test'","format":"json"}))]);
    let res = &r[0]["result"]["structuredContent"];
    assert_eq!(res["count"], 1);
    assert_eq!(res["rows"][0]["path"], "js/source.test.ts");
    assert_eq!(res["rows"][0]["line"], 2);
    assert!(res["rows"][0].get("meta").is_none());
    assert!(res["rows"][0].get("file").is_none());
}

#[test]
fn query_field_list_and_include_text_false() {
    let r = session(&[
        call(1, json!({"sql":"SELECT call AS c (name, path, line, text) FROM '*.test.ts' LIMIT 1","include_text":false,"format":"json"})),
    ]);
    let row = &r[0]["result"]["structuredContent"]["rows"][0];
    assert_eq!(row, &json!({"name":"test","path":"js/source.test.ts","line":2}));
}

#[test]
fn errors_are_tool_errors_not_crashes() {
    let r = session(&[
        call(1, json!({"sql":"SELECT"})),
        call(2, json!({})),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"nope"}}),
        json!({"jsonrpc":"2.0","id":4,"method":"nope"}),
        json!("not an object"),
    ]);
    assert_eq!(r[0]["result"]["isError"], true);
    assert_eq!(r[1]["result"]["isError"], true);
    assert_eq!(r[2]["error"]["code"], -32602);
    assert_eq!(r[3]["error"]["code"], -32601);
    assert_eq!(r.len(), 4, "request without id is ignored");
}

#[test]
fn compact_is_the_default_format() {
    let r = session(&[
        call(1, json!({"sql":"SELECT call AS c (path, line, column, name) FROM 'source.test.ts' WHERE c.name = 'test'"})),
        call(2, json!({"sql":"SELECT call AS c (path, line, text) FROM 'source.test.ts' WHERE c.args[0] = 'simple test'"})),
        call(3, json!({"sql":"SELECT call AS c FROM '*.nope'"})),
        call(4, json!({"sql":"SELECT call FROM '*'","format":"xml"})),
    ]);
    let text = |i: usize| r[i]["result"]["content"][0]["text"].as_str().unwrap().to_owned();
    assert_eq!(text(0), "2 rows · 1 files searched · exact `name` match; member calls a.b.name are NOT included (add OR c.extra.method = '...')\nline:col\tname\njs/source.test.ts\n  2:1\ttest\n  4:1\ttest");
    assert_eq!(text(1), "1 rows · 1 files searched\n\njs/source.test.ts:2\ntest('simple test', (arg) => {expect(arg).toBeDefined()})");
    assert_eq!(text(2), "0 rows", "no file matched: no scope suffix");
    assert!(r[0]["result"].get("structuredContent").is_none(), "compact: rows are not sent twice");
    assert_eq!(r[3]["result"]["isError"], true);
}

#[test]
fn mutate_zero_matches_is_a_tool_error() {
    let r = session(&[json!({
        "jsonrpc":"2.0","id":1,"method":"tools/call","params":{
            "name":"mutate","arguments":{
                "sql":"UPDATE function AS f FROM '*.test.ts' SET f.name = 'other' WHERE f.name = 'zz_absent'"
            }
        }
    })]);
    assert_eq!(r[0]["result"]["isError"], true);
    assert_eq!(r[0]["result"]["content"][0]["text"], "EditError: 0 rows matched");
}

#[test]
fn tool_descriptions_stay_short() {
    let r = session(&[json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})]);
    let tools = r[0]["result"]["tools"].to_string();
    // ~4 chars per token: keep both tools under ~500 tokens.
    assert!(tools.len() < 2200, "tool descriptions grew to {} chars", tools.len());
}
