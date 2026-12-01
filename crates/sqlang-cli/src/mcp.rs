//! Minimal MCP server over stdio (newline-delimited JSON-RPC 2.0).
//! Exposes one tool, `query`, that runs a SQL-lang query.

use std::io::{BufRead, Write};
use std::path::PathBuf;

use serde_json::{Value as Json, json};
use sqlang_core::{Registry, execute};

const DEFAULT_PROTOCOL: &str = "2025-06-18";

const TOOL_DESCRIPTION: &str = "\
Query source code with SQL. Returns matching code blocks with exact locations.

Syntax: SELECT <entity> [AS alias] FROM '<glob>'[, '<glob>'] [WHERE <expr>] [ORDER BY <expr> [ASC|DESC]] [LIMIT n]
Entities: call, function, class, variable, functionDefinition (call + function), *
Row fields: kind, lang, name, args (call: literal arg values; function: params), text,
  line, column, endLine, endColumn (1-based, end exclusive), extra.<key> (language-specific),
  meta.path, meta.size, meta.created, meta.modified (ISO-8601 UTC), meta.mode ('644'), meta.rights ('rw-r--r--')
Operators: = == === != !== < > <= >= AND && OR || NOT ! LIKE ('%' any, '_' one char)
A glob without '/' matches by file name anywhere; .gitignore is respected.

Example: SELECT call AS c FROM '*.test.ts' WHERE c.name = 'test' AND c.args[0] LIKE '%login%' LIMIT 5";

fn tool_schema() -> Json {
    json!({
        "name": "query",
        "title": "SQL-lang query",
        "description": TOOL_DESCRIPTION,
        "inputSchema": {
            "type": "object",
            "properties": {
                "sql": { "type": "string", "description": "SQL-lang query" },
                "cwd": { "type": "string", "description": "Root directory to search (default: server working directory)" },
                "include_text": { "type": "boolean", "description": "Include full code text of each row (default: true). Set false to get only locations and names.", "default": true }
            },
            "required": ["sql"]
        },
        "annotations": { "readOnlyHint": true, "openWorldHint": false }
    })
}

fn call_query(args: &Json, registry: &Registry) -> Json {
    let Some(sql) = args.get("sql").and_then(Json::as_str) else {
        return tool_error("missing required argument 'sql'");
    };
    let cwd = match args.get("cwd").and_then(Json::as_str) {
        Some(c) => PathBuf::from(c),
        None => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
    };
    let include_text = args.get("include_text").and_then(Json::as_bool).unwrap_or(true);

    match execute(sql, registry, &cwd) {
        Ok(out) => {
            let mut rows = serde_json::to_value(&out.rows).unwrap_or(Json::Null);
            if let Json::Array(items) = &mut rows {
                for row in items.iter_mut().filter_map(Json::as_object_mut) {
                    // Absolute paths waste agent context; meta.path is relative.
                    row.remove("file");
                    if !include_text {
                        row.remove("text");
                    }
                }
            }
            let body = json!({ "count": out.rows.len(), "rows": rows, "warnings": out.warnings });
            json!({
                "content": [{ "type": "text", "text": body.to_string() }],
                "structuredContent": body,
                "isError": false
            })
        }
        Err(e) => tool_error(&e.to_string()),
    }
}

fn tool_error(msg: &str) -> Json {
    json!({ "content": [{ "type": "text", "text": msg }], "isError": true })
}

fn handle(req: &Json, registry: &Registry) -> Option<Json> {
    let id = req.get("id")?.clone(); // notifications have no id → no response
    let method = req.get("method").and_then(Json::as_str).unwrap_or("");
    let params = req.get("params").cloned().unwrap_or(Json::Null);

    let result = match method {
        "initialize" => {
            let version = params
                .get("protocolVersion")
                .and_then(Json::as_str)
                .unwrap_or(DEFAULT_PROTOCOL);
            json!({
                "protocolVersion": version,
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "sqlang", "version": env!("CARGO_PKG_VERSION") }
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": [tool_schema()] }),
        "tools/call" => match params.get("name").and_then(Json::as_str) {
            Some("query") => call_query(params.get("arguments").unwrap_or(&Json::Null), registry),
            other => {
                return Some(rpc_error(id, -32602, &format!("unknown tool {other:?}")));
            }
        },
        _ => return Some(rpc_error(id, -32601, &format!("method not found: {method}"))),
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

fn rpc_error(id: Json, code: i64, message: &str) -> Json {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

pub fn serve(registry: &Registry) -> std::io::Result<()> {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let response = match serde_json::from_str::<Json>(&line) {
            Ok(req) => handle(&req, registry),
            Err(e) => Some(rpc_error(Json::Null, -32700, &format!("parse error: {e}"))),
        };
        if let Some(resp) = response {
            writeln!(stdout, "{resp}")?;
            stdout.flush()?;
        }
    }
    Ok(())
}
