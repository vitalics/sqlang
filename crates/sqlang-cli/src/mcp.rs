//! Minimal MCP server over stdio (newline-delimited JSON-RPC 2.0).
//! Tools: `query` (read-only SQL-lang query) and `mutate` (write statements).

use std::io::{BufRead, Write};
use std::path::PathBuf;

use serde_json::{Value as Json, json};
use sqlang_core::{Cache, Options, Registry, execute_with};

const DEFAULT_PROTOCOL: &str = "2025-06-18";

// Descriptions are sent to the model once per session: every word costs
// tokens. Keep them to grammar + one example; docs/ has the rest.
const TOOL_DESCRIPTION: &str = "\
Query code with SQL. Results are complete: header shows rows + files searched.
SELECT <entity> [AS a] [(field,..)] [FROM '<glob>',..] [[LEFT|RIGHT|FULL] JOIN <entity> AS b [IN '<glob>'] ON <expr>] [WHERE <expr>] [ORDER BY <expr> [DESC]] [LIMIT n]
entity: call function type variable module * | kind: {KINDS}
fields: name kind args generics text path line column endLine endColumn extra.* meta.* (default: all but meta).
ops: = != < > <= >= LIKE IN AND OR NOT IS NULL; c.args[0]. Call name = whole callee; methods: c.extra.method = 'm'.
No FROM = all source files. Glob without '/' = file name anywhere.
(count(*) AS n) .. GROUP BY e [HAVING ..]; + - * /. EXPLAIN [ANALYZE] <SELECT>.
e.g. SELECT call AS c (path,line) WHERE c.name = 'fetch' OR c.extra.method = 'fetch'";

/// `class interface enum typeAlias (type); function arrow method (function); ...`
fn kinds_help(registry: &Registry) -> String {
    let mut parts = Vec::new();
    for cat in sqlang_core::Category::ALL {
        let mut names: Vec<&str> = Vec::new();
        for k in registry.languages().flat_map(|l| l.kinds()) {
            // Kinds named like their category add nothing: `call` is already listed.
            if k.category == cat && k.name != cat.as_str() && !names.contains(&k.name) {
                names.push(k.name);
            }
        }
        if !names.is_empty() {
            parts.push(format!("{} ({})", names.join(" "), cat.as_str()));
        }
    }
    parts.join("; ")
}

/// The `query` tool description (also printed by `sqlang agents-md`).
pub fn query_description(registry: &Registry) -> String {
    TOOL_DESCRIPTION.replace("{KINDS}", &kinds_help(registry))
}

/// The `mutate` tool description (also printed by `sqlang agents-md`).
pub fn mutate_description() -> &'static str {
    MUTATE_DESCRIPTION
}

fn tool_schema(registry: &Registry) -> Json {
    json!({
        "name": "query",
        "description": query_description(registry),
        "inputSchema": {
            "type": "object",
            "properties": {
                "sql": { "type": "string" },
                "cwd": { "type": "string" },
                "include_text": { "type": "boolean" },
                "format": { "enum": ["compact", "json"] }
            },
            "required": ["sql"]
        },
        "annotations": { "readOnlyHint": true }
    })
}

/// The SCIP index named by `sqlang mcp --scip`, reloaded when the file
/// changes: agents re-run the indexer after editing, and RENAME refuses to
/// work from a stale index.
pub struct Symbols {
    path: Option<PathBuf>,
    loaded: std::cell::RefCell<Option<(std::time::SystemTime, std::rc::Rc<sqlang_core::SymbolIndex>)>>,
}

impl Symbols {
    pub fn new(path: Option<PathBuf>) -> Symbols {
        Symbols { path, loaded: Default::default() }
    }

    fn get(&self) -> Result<Option<std::rc::Rc<sqlang_core::SymbolIndex>>, String> {
        let Some(path) = &self.path else { return Ok(None) };
        let mtime = std::fs::metadata(path).and_then(|m| m.modified()).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut slot = self.loaded.borrow_mut();
        if let Some((t, ix)) = slot.as_ref()
            && *t == mtime
        {
            return Ok(Some(ix.clone()));
        }
        let ix = std::rc::Rc::new(sqlang_scip::load(path)?);
        *slot = Some((mtime, ix.clone()));
        Ok(Some(ix))
    }
}

/// The name index named by `sqlang mcp --index`, reloaded when the file changes.
pub struct Names {
    path: Option<PathBuf>,
    loaded: std::cell::RefCell<Option<(std::time::SystemTime, std::rc::Rc<sqlang_core::NameIndex>)>>,
}

impl Names {
    pub fn new(path: Option<PathBuf>) -> Names {
        Names { path, loaded: Default::default() }
    }

    fn get(&self) -> Result<Option<std::rc::Rc<sqlang_core::NameIndex>>, String> {
        let Some(path) = &self.path else { return Ok(None) };
        let mtime = std::fs::metadata(path)
            .and_then(|m| m.modified())
            .map_err(|e| format!("{}: {e} (build it with `sqlang index`)", path.display()))?;
        let mut slot = self.loaded.borrow_mut();
        if let Some((t, ix)) = slot.as_ref()
            && *t == mtime
        {
            return Ok(Some(ix.clone()));
        }
        let ix = std::rc::Rc::new(sqlang_core::NameIndex::load(path)?);
        *slot = Some((mtime, ix.clone()));
        Ok(Some(ix))
    }
}

impl Names {
    /// Persist entries refreshed by the call; the next `get` reloads the file.
    fn save(&self, ix: &sqlang_core::NameIndex, cwd: &std::path::Path) {
        if let Some(path) = &self.path
            && let Err(e) = ix.save_updates(path, cwd)
        {
            eprintln!("sqlang mcp: index not updated: {e}");
        }
    }
}

/// Optional indexes for one tool call.
pub struct Indexes<'a> {
    pub symbols: &'a Symbols,
    pub names: &'a Names,
}

fn call_query(args: &Json, registry: &Registry, cache: Option<&Cache>, ixs: &Indexes) -> Json {
    let symbols = ixs.symbols;
    let Some(sql) = args.get("sql").and_then(Json::as_str) else {
        return tool_error("missing required argument 'sql'");
    };
    let cwd = match args.get("cwd").and_then(Json::as_str) {
        Some(c) => PathBuf::from(c),
        None => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
    };
    let include_text = args.get("include_text").and_then(Json::as_bool).unwrap_or(true);
    let compact = match args.get("format").and_then(Json::as_str) {
        None | Some("compact") => true,
        Some("json") => false,
        Some(other) => return tool_error(&format!("unknown format '{other}': use compact or json")),
    };

    let ix = match symbols.get() {
        Ok(ix) => ix,
        Err(e) => return tool_error(&e),
    };
    let names = match ixs.names.get() {
        Ok(n) => n,
        Err(e) => return tool_error(&e),
    };
    let mut opts = Options::new(&cwd);
    if let Some(c) = cache {
        opts = opts.cache(c);
    }
    if let Some(ix) = &ix {
        opts = opts.symbols(ix);
    }
    if let Some(n) = &names {
        opts = opts.index(n);
    }
    // EXPLAIN [ANALYZE] answers with the plan text instead of rows.
    if let Ok(sqlang_core::Statement::Explain { query, analyze }) = sqlang_core::parse_statement(sql) {
        let res = sqlang_core::explain(&query, analyze, registry, &opts);
        if let Some(n) = &names {
            ixs.names.save(n, &cwd);
        }
        return match res {
            Ok(text) => json!({ "content": [{ "type": "text", "text": text }], "isError": false }),
            Err(e) => tool_error(&e.to_string()),
        };
    }
    let result = execute_with(sql, registry, &opts);
    if let Some(n) = &names {
        ixs.names.save(n, &cwd);
    }
    // The server is long-lived: the cache stays warm in memory between calls,
    // and is persisted so the next session starts warm too.
    if let Some(c) = cache
        && let Err(e) = c.save()
    {
        eprintln!("sqlang mcp: cache not saved to {}: {e}", c.location().display());
    }
    match result {
        Ok(out) => {
            let mut rows = out.projected();
            if !include_text {
                for r in &mut rows {
                    if let sqlang_core::Value::Map(m) = r {
                        m.remove("text");
                    }
                }
            }
            if compact {
                // Text only: no structuredContent, so the rows are not sent twice.
                return json!({ "content": [{ "type": "text", "text": crate::compact::render_with(&rows, &out.warnings, out.files_searched, out.coverage.as_deref()) }], "isError": false });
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
Edit code with SQL. Dry run (returns a diff) unless apply=true. Refuses edits that would break syntax.
UPDATE <entity> AS a FROM '<glob>' SET a.name|a.text|a.args[N] = '<value>' [WHERE ..] [LIMIT n]
DELETE <entity> AS a FROM '<glob>' [WHERE ..]  -- whole statement
INSERT INTO '<file>' [AT START|AT END|BEFORE (SELECT <entity> AS x WHERE ..)|AFTER (..)] VALUES ('<code>',..)
UPSERT <entity> INTO '<file>' VALUES ('<code>')  -- replace same kind+name, else append
RENAME <entity> AS a FROM '<glob>' WHERE .. TO '<new>'  -- by symbol (needs --scip)
Strings support \\n \\t.";

fn mutate_schema() -> Json {
    json!({
        "name": "mutate",
        "description": MUTATE_DESCRIPTION,
        "inputSchema": {
            "type": "object",
            "properties": {
                "sql": { "type": "string" },
                "cwd": { "type": "string" },
                "apply": { "type": "boolean" },
                "format": { "enum": ["compact", "json"] }
            },
            "required": ["sql"]
        },
        // readOnlyHint defaults to false; destructiveHint is what clients act on.
        "annotations": { "destructiveHint": true }
    })
}

fn call_mutate(args: &Json, registry: &Registry, ixs: &Indexes) -> Json {
    let symbols = ixs.symbols;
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
    let ix = match symbols.get() {
        Ok(ix) => ix,
        Err(e) => return tool_error(&e),
    };
    let names = match ixs.names.get() {
        Ok(n) => n,
        Err(e) => return tool_error(&e),
    };
    let mut opts = Options::new(&cwd);
    if let Some(ix) = &ix {
        opts = opts.symbols(ix);
    }
    if let Some(n) = &names {
        opts = opts.index(n);
    }
    let planned = sqlang_core::plan(&statement, registry, &opts);
    if let Some(n) = &names {
        ixs.names.save(n, &cwd);
    }
    let plan = match planned {
        Ok(p) => p,
        Err(e) => return tool_error(&e.to_string()),
    };
    let applied = apply && !plan.is_empty();
    if applied && let Err(e) = plan.apply() {
        return tool_error(&e.to_string());
    }
    if args.get("format").and_then(Json::as_str) != Some("json") {
        let verb = if applied { "applied" } else { "dry run (apply=true to write)" };
        let mut text = if plan.is_empty() {
            format!("matched {} rows, result identical\n", plan.matched)
        } else {
            format!("{verb}: {} edit(s) in {} file(s)\n", plan.edits(), plan.changes.len())
        };
        for w in &plan.warnings {
            text.push_str(&format!("\n! {w}"));
        }
        text.push_str(&plan.diff());
        return json!({ "content": [{ "type": "text", "text": text }], "isError": false });
    }
    let files: Vec<_> = plan
        .changes
        .iter()
        .map(|c| json!({ "path": c.rel, "edits": c.edits, "created": c.before.is_none() }))
        .collect();
    let body = json!({
        "applied": applied,
        "edits": plan.edits(),
        "matched": plan.matched,
        "files": files,
        "diff": plan.diff(),
        "warnings": plan.warnings,
    });
    json!({ "content": [{ "type": "text", "text": body.to_string() }], "structuredContent": body, "isError": false })
}

fn tool_error(msg: &str) -> Json {
    json!({ "content": [{ "type": "text", "text": msg }], "isError": true })
}

fn handle(req: &Json, registry: &Registry, cache: Option<&Cache>, ixs: &Indexes) -> Option<Json> {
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
            Some("query") => call_query(params.get("arguments").unwrap_or(&Json::Null), registry, cache, ixs),
            Some("mutate") => call_mutate(params.get("arguments").unwrap_or(&Json::Null), registry, ixs),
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

pub fn serve(registry: &Registry, cache: Option<&Cache>, scip: Option<PathBuf>, index: Option<PathBuf>) -> std::io::Result<()> {
    let symbols = Symbols::new(scip);
    let names = Names::new(index);
    let ixs = Indexes { symbols: &symbols, names: &names };
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let response = match serde_json::from_str::<Json>(&line) {
            Ok(req) => handle(&req, registry, cache, &ixs),
            Err(e) => Some(rpc_error(Json::Null, -32700, &format!("parse error: {e}"))),
        };
        if let Some(resp) = response {
            writeln!(stdout, "{resp}")?;
            stdout.flush()?;
        }
    }
    Ok(())
}
