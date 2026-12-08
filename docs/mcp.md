# MCP server

`sqlang mcp` runs a [Model Context Protocol](https://modelcontextprotocol.io) server over stdio, so an AI agent can query code without shell access.

## Setup

```bash
cargo install --path crates/sqlang-cli

# Claude Code
claude mcp add sqlang -- sqlang mcp
```

Other clients (JSON config):

```json
{
  "mcpServers": {
    "sqlang": { "command": "sqlang", "args": ["mcp"] }
  }
}
```

The server searches its working directory unless a call passes `cwd`. `sqlang mcp --index` uses the name index ([index.md](index.md)) and reloads it when `sqlang index` rewrites it. `sqlang mcp --scip index.scip` loads a semantic index for `RENAME` and `extra.symbol`; the server reloads it whenever the file changes, so an agent can re-run the indexer after editing. `sqlang mcp --cache` keeps parsed rows in memory between calls and persists them ([cache.md](cache.md)).

## Without MCP: shell + instructions

In Claude Code the CLI is cheaper than the MCP server: Bash is always loaded, so there is no tool schema in the prompt and no tool-loading turn ([benchmark](benchmark.md#cli-instead-of-mcp)).

```bash
sqlang agents-md >> CLAUDE.md          # or AGENTS.md for Codex and others
```

It prints a section with the query and refactoring syntax, how to run it, and the permission to add to `.claude/settings.json` (`"allow": ["Bash(sqlang:*)"]`).

## Tool: `query`

Read-only (`readOnlyHint: true`). The description holds the grammar, so the agent needs no extra docs. Both tool descriptions together cost about 620 `cl100k_base` tokens once per session in the current schema; the exact amount changes with the schema and tokenizer.

| Argument | Type | Default | Meaning |
|---|---|---|---|
| `sql` | string | required | SQL-lang query |
| `cwd` | string | server cwd | Root directory to search |
| `include_text` | bool | `true` | `false` drops `text` from every row |
| `format` | `compact` \| `json` | `compact` | Response shape, see below |

**`compact` (default)** is plain text shaped to save tokens. With no `text` selected, it is a table with rows grouped by file:

```
3 rows
line:col	name
src/api.ts
  12:5	fetchUser
  40:9	fetchUser
src/app.ts
  7:3	fetchUser
! 1 file(s) skipped: fixtures/broken.ts
```

With `text` selected, it is one block per row:

```
1 rows

src/api.ts:12
export function fetchUser(id: string) {
  return http.get(id);
}
```

- Nested fields are flattened (`meta.size`, `f.name` for JOINs), lists are compact JSON, and null is `-`.
- Skipped files are listed by path only, at most 3.
- No `structuredContent` is sent, so rows are not delivered twice.

**`json`** returns `{"count", "rows", "warnings"}` as text and as `structuredContent`, for clients that parse results.

Errors (bad syntax, unknown field) come back as `isError: true` with the message, so the agent can fix the query and retry. `EXPLAIN [ANALYZE] SELECT ...` through `query` returns the plan text ([syntax.md](syntax.md#explain-and-explain-analyze)): useful when a query is slow or returns 0 rows.

## Tool: `mutate`

Refactoring with `UPDATE`, `DELETE`, `INSERT`, `UPSERT` ([refactoring.md](refactoring.md)). Annotated `destructiveHint: true`; **dry run unless `apply: true`**.

| Argument | Type | Default | Meaning |
|---|---|---|---|
| `sql` | string | required | Write statement |
| `cwd` | string | server cwd | Root directory |
| `apply` | bool | `false` | Write the changes |
| `format` | `compact` \| `json` | `compact` | `compact`: a status line, warnings, then the diff as plain text |

`format: json` returns:

```json
{ "applied": false, "edits": 3, "files": [{ "path": "src/a.ts", "edits": 3, "created": false }],
  "diff": "--- a/src/a.ts\n+++ b/src/a.ts\n...", "warnings": [] }
```

Suggested agent loop: call `mutate` without `apply`, check the diff, then call again with `apply: true`. Refusals (syntax would break, overlapping edits, ambiguous anchor, file changed meanwhile) come back as `isError: true`, and nothing is written.

## Writing cheap queries

Context is the cost. In order of impact:

1. **Select fields.** For "where is X used", ask only for location: `(path, line, column)`. For "show me X", add `text`.
2. **Narrow the glob.** `'packages/vite/src/**/*.ts'` only walks `packages/vite/src/`: 2.3× faster than `'*.ts'` on vite.
3. **Use `LIMIT`** when one match is enough; it also stops scanning early.
4. **Filter by `name` first.** `name` is exact and cheap; `text LIKE '%x%'` works but matches more.

| Task | Query |
|---|---|
| Show a test by name | `SELECT call AS c (path, line, text) FROM '*.test.ts' WHERE c.name = 'test' AND c.args[0] = '...' LIMIT 1` |
| Show a function | `SELECT function AS f (path, line, text) FROM '*.ts' WHERE f.name = 'foo' LIMIT 1` |
| Find usages | `SELECT call AS c (path, line, column) FROM '*.ts' WHERE c.name = 'foo'` |
| List tests in a file | `SELECT call AS c (name, args, line) FROM '*.spec.ts' WHERE c.name = 'test' AND c.path LIKE '%static.spec.ts'` |
| Recently changed functions | `SELECT function AS f (name, path, line) FROM 'src/**/*.ts' WHERE f.meta.modified > '2026-11-01'` |

## Protocol details

- Transport: newline-delimited JSON-RPC 2.0 on stdin / stdout.
- Methods: `initialize`, `ping`, `tools/list`, `tools/call`. Notifications are accepted and not answered.
- `protocolVersion`: echoes the client's version (default `2025-06-18`).
- Implemented without an SDK (~150 lines, `crates/sqlang-cli/src/mcp.rs`), no async runtime.
