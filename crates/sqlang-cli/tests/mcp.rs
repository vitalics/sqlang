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
    let r = session(&[call(1, json!({"sql":"SELECT call AS c FROM '*.test.ts' WHERE c.args[0] = 'simple test'"}))]);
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
        call(1, json!({"sql":"SELECT call AS c (name, path, line, text) FROM '*.test.ts' LIMIT 1","include_text":false})),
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
