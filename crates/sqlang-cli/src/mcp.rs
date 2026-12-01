//! Minimal MCP server over stdio (newline-delimited JSON-RPC 2.0).
//! Exposes one tool, `query`, that runs a SQL-lang query.

use std::io::{BufRead, Write};
use std::path::PathBuf;

use serde_json::{Value as Json, json};
use sqlang_core::{Cache, Options, Registry, execute_with};

const DEFAULT_PROTOCOL: &str = "2025-06-18";

const TOOL_DESCRIPTION: &str = "\
Query source code with SQL. Returns matching code blocks with exact locations.

Syntax: SELECT <entity> [AS alias] [(field, ...)] FROM '<glob>'[, '<glob>'] [WHERE <expr>] [ORDER BY <expr> [ASC|DESC]] [LIMIT n]
Entity = a portable category (works in every language) or a language-specific kind:
  categories: call, function, type, variable, module, functionDefinition (call + function), *
{KINDS}
  Files of a language without that kind (e.g. class in Go) yield no rows.
Row fields: kind, category, lang, name, args (call: literal arg values, callbacks as '<fn>'; function: params),
  generics (type params / call type args), text,
  path (relative), line, column, endLine, endColumn (1-based, end exclusive), extra.<key> (language-specific),
  meta.path, meta.size, meta.created, meta.modified (ISO-8601 UTC), meta.mode ('644'), meta.rights ('rw-r--r--')
Field list picks returned fields, e.g. (name, path, line, meta.modified); default = all except meta and file.
Operators: = == === != !== < > <= >= AND && OR || NOT ! LIKE ('%' any, '_' one char)
A glob without '/' matches by file name anywhere; .gitignore is respected.

Example: SELECT call AS c FROM '*.test.ts' WHERE c.name = 'test' AND c.args[0] LIKE '%login%' LIMIT 5";

/// Per-language kinds, grouped by category: `  js: type = class, interface; ...`.
fn kinds_help(registry: &Registry) -> String {
    registry
        .languages()
        .map(|lang| {
            let groups: Vec<String> = sqlang_core::Category::ALL
                .iter()
                .filter_map(|cat| {
                    let names: Vec<_> = lang.kinds().iter().filter(|k| k.category == *cat).map(|k| k.name).collect();
                    (!names.is_empty()).then(|| format!("{} = {}", cat.as_str(), names.join(", ")))
                })
                .collect();
            format!("  {} kinds: {}", lang.id(), groups.join("; "))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn tool_schema(registry: &Registry) -> Json {
    json!({
        "name": "query",
        "title": "SQL-lang query",
        "description": TOOL_DESCRIPTION.replace("{KINDS}", &kinds_help(registry)),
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

fn call_query(args: &Json, registry: &Registry, cache: Option<&Cache>) -> Json {
    let Some(sql) = args.get("sql").and_then(Json::as_str) else {
        return tool_error("missing required argument 'sql'");
    };
    let cwd = match args.get("cwd").and_then(Json::as_str) {
        Some(c) => PathBuf::from(c),
        None => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
    };
    let include_text = args.get("include_text").and_then(Json::as_bool).unwrap_or(true);

    let mut opts = Options::new(&cwd);
    if let Some(c) = cache {
        opts = opts.cache(c);
    }
    let result = execute_with(sql, registry, &opts);
    // The server is long-lived: the cache stays warm in memory between calls,
    // and is persisted so the next session starts warm too.
    if let Some(c) = cache
        && let Err(e) = c.save()
    {
        eprintln!("sqlang mcp: cache not saved to {}: {e}", c.location().display());
    }
    match result {
        Ok(out) => {
            let mut rows = serde_json::to_value(out.projected()).unwrap_or(Json::Null);
            if !include_text && let Json::Array(items) = &mut rows {
                for row in items.iter_mut().filter_map(Json::as_object_mut) {
                    row.remove("text");
                }
            }
            let body = json!({ "count": out.len(), "rows": rows, "warnings": out.warnings });
            json!({
                "content": [{ "type": "text", "text": body.to_string() }],
                "structuredContent": body,
                "isError": false
            })
        }
        Err(e) => tool_error(&e.to_string()),
    }
}

const MUTATE_DESCRIPTION: &str = "\
Change source files with SQL-lang write statements. Dry run by default: returns a unified diff and
changes nothing. Pass apply=true to write. A change that would introduce syntax errors, overlapping
edits, or an ambiguous anchor is refused with an error and nothing is written.

UPDATE <entity> [AS a] FROM '<glob>' SET a.name = '<new>' [, a.text = '<code>'] [WHERE ...] [LIMIT n]
  name: renames the node's name (callee for calls); text: replaces the whole node
DELETE <entity> [AS a] FROM '<glob>' [WHERE ...] [LIMIT n]
  removes the whole statement (export / const / ; included) and its now-empty line
INSERT INTO '<file>' [AT START | AT END | BEFORE (SELECT <entity> AS x WHERE ...) | AFTER (SELECT ...)] VALUES ('<code>', ...)
  anchor must match exactly one node in <file>; default AT END; AT START/END create the file if missing
UPSERT <entity> INTO '<file>' VALUES ('<code>', ...)
  replaces the node with the same kind and name as the one in <code>, or appends it

Example: UPDATE call AS c FROM 'src/**/*.ts' SET c.name = 'fetchUser' WHERE c.name = 'getUser'";

fn mutate_schema() -> Json {
    json!({
        "name": "mutate",
        "title": "SQL-lang refactor",
        "description": MUTATE_DESCRIPTION,
        "inputSchema": {
            "type": "object",
            "properties": {
                "sql": { "type": "string", "description": "UPDATE, DELETE, INSERT or UPSERT statement" },
                "cwd": { "type": "string", "description": "Root directory (default: server working directory)" },
                "apply": { "type": "boolean", "description": "Write the changes (default: false = dry run)", "default": false }
            },
            "required": ["sql"]
        },
        "annotations": { "readOnlyHint": false, "destructiveHint": true, "idempotentHint": false, "openWorldHint": false }
    })
}

fn call_mutate(args: &Json, registry: &Registry) -> Json {
    let Some(sql) = args.get("sql").and_then(Json::as_str) else {
        return tool_error("missing required argument 'sql'");
    };
    let cwd = match args.get("cwd").and_then(Json::as_str) {
        Some(c) => PathBuf::from(c),
        None => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
    };
    let apply = args.get("apply").and_then(Json::as_bool).unwrap_or(false);
    let statement = match sqlang_core::parse_statement(sql) {
        Ok(sqlang_core::Statement::Select(_)) => return tool_error("SELECT does not change files: use the query tool"),
        Ok(s) => s,
        Err(e) => return tool_error(&e.to_string()),
    };
    let plan = match sqlang_core::plan(&statement, registry, &Options::new(&cwd)) {
        Ok(p) => p,
        Err(e) => return tool_error(&e.to_string()),
    };
    let applied = apply && !plan.is_empty();
    if applied && let Err(e) = plan.apply() {
        return tool_error(&e.to_string());
    }
    let files: Vec<_> = plan
        .changes
        .iter()
        .map(|c| json!({ "path": c.rel, "edits": c.edits, "created": c.before.is_none() }))
        .collect();
    let body = json!({
        "applied": applied,
        "edits": plan.edits(),
        "files": files,
        "diff": plan.diff(),
        "warnings": plan.warnings,
    });
    json!({ "content": [{ "type": "text", "text": body.to_string() }], "structuredContent": body, "isError": false })
}

fn tool_error(msg: &str) -> Json {
    json!({ "content": [{ "type": "text", "text": msg }], "isError": true })
}

fn handle(req: &Json, registry: &Registry, cache: Option<&Cache>) -> Option<Json> {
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
        "tools/list" => json!({ "tools": [tool_schema(registry), mutate_schema()] }),
        "tools/call" => match params.get("name").and_then(Json::as_str) {
            Some("query") => call_query(params.get("arguments").unwrap_or(&Json::Null), registry, cache),
            Some("mutate") => call_mutate(params.get("arguments").unwrap_or(&Json::Null), registry),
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

pub fn serve(registry: &Registry, cache: Option<&Cache>) -> std::io::Result<()> {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let response = match serde_json::from_str::<Json>(&line) {
            Ok(req) => handle(&req, registry, cache),
            Err(e) => Some(rpc_error(Json::Null, -32700, &format!("parse error: {e}"))),
        };
        if let Some(resp) = response {
            writeln!(stdout, "{resp}")?;
            stdout.flush()?;
        }
    }
    Ok(())
}
