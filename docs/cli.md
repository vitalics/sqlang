# Command-line interface

`sqlang` executes one statement against source files below the current working directory. Run `sqlang help` for the built-in summary or `man man/sqlang.1` from a source checkout for the manual.

## Invocation

```text
sqlang [flags] "<statement>"
sqlang help
sqlang index [--index-location <path>]
sqlang mcp [cache, name-index, and SCIP flags]
sqlang agents-md
sqlang self-update [--check] [--version <vX.Y.Z>]
```

Quote the statement so your shell does not expand globs or interpret operators:

```bash
sqlang --compact "SELECT function AS f (path, line, text) FROM '*.ts' WHERE f.name = 'load'"
```

Multi-line statements are allowed:

```bash
sqlang --compact "SELECT call AS c (name, path, line)
                  FROM 'src/**/*.ts'
                  WHERE c.extra.method = 'get'
                  ORDER BY c.path, c.line
                  LIMIT 50"
```

## Global flags

| Flag | Meaning |
|---|---|
| `-h`, `--help` | Print help and enabled language IDs, then exit. |
| `--json` | Emit JSON rows or a JSON write plan. |
| `--compact` | Emit token-efficient tables or source blocks. For SELECT, takes precedence over `--json`. |
| `--stats` | Print cache, name-index, and scan statistics to standard error. |
| `--write` | Apply a write plan. Without it, writes are dry runs. |
| `--scip <index.scip>` | Load a semantic index for `extra.symbol` and `RENAME`. |
| `--index` | Use `.sqlangindex` for eligible name queries. |
| `--index-location <path>` | Use a custom name-index path; implies `--index`. |
| `--cache` | Reuse extracted rows from `.sqlangcache`. |
| `--cache-location <path>` | Use a custom cache path; implies `--cache`. |
| `--cache-strategy <metadata\|content>` | Detect changes with size/mtime or content hashes; implies `--cache`. |

Flags belong before the statement:

```bash
sqlang --cache --cache-strategy content --compact \
  "SELECT function AS f (path, line) FROM '*.py' WHERE f.extra.async"
```

## Output formats

### Default text

Default output is intended for interactive source inspection and includes locations, row information, and source text.

```bash
sqlang "SELECT function AS f FROM 'src/math.ts' WHERE f.name = 'add'"
```

The CLI text output includes `text` even when a field list omits it. Field lists control JSON and MCP projection; use compact mode when minimizing text output matters.

### Compact text

Without selected `text`, compact mode groups rows by file and prints a small table:

```bash
sqlang --compact "SELECT function AS f (name, path, line) FROM 'src/**/*.ts' WHERE f.extra.async"
```

```text
2 rows
line:col	name
src/api.ts
  10:5	loadUser
src/jobs.ts
  4:5	refresh
```

When `text` is selected, compact mode prints a source block per match. This is usually the best format for AI agents.

### JSON

```bash
sqlang --json "SELECT function AS f (name, path, line, args) FROM 'src/math.ts'"
```

```json
{
  "count": 1,
  "rows": [
    {
      "name": "add",
      "path": "src/math.ts",
      "line": 1,
      "args": ["a: number", "b: number"]
    }
  ],
  "warnings": []
}
```

Redirect standard output to a file for scripts. Diagnostics and statistics use standard error:

```bash
sqlang --json "SELECT type AS t (name, path, line) FROM '*.py'" > types.json
```

Use `jq` for shell pipelines:

```bash
sqlang --json "SELECT call AS c (name, path, line) FROM '*.ts'" |
  jq -r '.rows[] | "\(.path):\(.line): \(.name)"'
```

A JOIN returns one object per row, keyed by the query aliases. Aggregate queries return the selected grouping and aggregate fields.

## Query commands

Find and show a definition:

```bash
sqlang --compact "SELECT function AS f (path, line, text) FROM '*.go' WHERE f.name = 'Run' LIMIT 1"
```

List locations only:

```bash
sqlang --compact "SELECT import AS i (name, extra.local, path, line) FROM '*.py'"
```

Inspect execution rather than guess why a query is slow or empty:

```bash
sqlang "EXPLAIN SELECT function AS f FROM 'src/**/*.rs' WHERE f.name = 'main'"
sqlang "EXPLAIN ANALYZE SELECT function AS f FROM 'src/**/*.rs' WHERE f.name = 'main'"
```

See [Query syntax](syntax.md) for all read statements.

## Write commands

All writes are dry runs unless `--write` is present:

```bash
sqlang "DELETE call AS c FROM 'src/**/*.ts' WHERE c.name = 'console.log'"
sqlang --write "DELETE call AS c FROM 'src/**/*.ts' WHERE c.name = 'console.log'"
```

The dry run prints a unified diff. `--json` returns fields including `applied`, `edits`, `files`, `diff`, and `warnings`, useful for automation that reviews a plan before applying it.

For compiler-aware rename:

```bash
sqlang --scip index.scip "RENAME function AS f FROM 'src/lib.rs' WHERE f.name = 'old' TO 'new'"
sqlang --scip index.scip --write "RENAME function AS f FROM 'src/lib.rs' WHERE f.name = 'old' TO 'new'"
```

See [Refactoring](refactoring.md) before automating writes.

## Name-index command

Build `.sqlangindex` for the current repository:

```bash
sqlang index
sqlang --index "SELECT method AS m (path, line) FROM '*.cs' WHERE m.name = 'GetAccount'"
```

Use another location:

```bash
sqlang index --index-location .cache/names
sqlang --index-location .cache/names "SELECT function AS f (path, line) WHERE f.name = 'main'"
```

Eligible stale or missing entries are refreshed automatically. See [Name index](index.md).

## Agent-instructions command

```bash
sqlang agents-md
sqlang agents-md >> AGENTS.md
```

This prints a concise SQL-lang usage section for agent instruction files. Inspect the generated text before appending it to an existing file.

## MCP command

```bash
sqlang mcp
sqlang mcp --cache --index --scip index.scip
```

MCP uses newline-delimited JSON-RPC over standard input and output. It is not a query mode for an interactive terminal. See [MCP integration](mcp.md).

## Exit status and scripting

| Status | Meaning |
|---:|---|
| `0` | The command completed, including a SELECT with zero matches. |
| `1` | Invalid arguments or SQL, unknown fields, index errors, query errors, refused write plans, or failed writes. |

Example: fail a CI script when direct `TODO` markers appear in selected calls, while treating query errors separately:

```bash
output=$(sqlang --json "SELECT call AS c (name, path, line)
                        FROM 'src/**/*.ts' WHERE c.name = 'debugTodo'") || exit 1
count=$(printf '%s' "$output" | jq '.count')
if [ "$count" -ne 0 ]; then
  printf '%s\n' "$output" | jq -r '.rows[] | "\(.path):\(.line): unexpected \(.name)"'
  exit 1
fi
```

SQL-lang is not a semantic linter. A successful query proves only that its syntactic filters found the requested rows.

## Generated files

- `.sqlangcache` is the default parsed-row cache.
- `.sqlangindex` is the default name index.
- `index.scip` is a common indexer output name, but SQL-lang loads SCIP only when `--scip` is supplied.

Do not commit local cache or name-index files. The repository's `.gitignore` already excludes the first two defaults.
