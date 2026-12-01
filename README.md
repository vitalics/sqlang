# SQL-lang

Query source code with SQL.

```bash
cargo run -p sqlang-cli -- "SELECT functionDefinition AS fn FROM '*.test.ts' WHERE fn.args[0] === 'simple test' LIMIT 1"
```

## Syntax

```
SELECT <entity> [AS alias] [(field, ...)] FROM '<glob>'[, '<glob>'] [WHERE <expr>] [ORDER BY <expr> [ASC|DESC]] [LIMIT n]
```

- Field list: `SELECT call AS c (name, path, line, meta.modified) FROM ...`. Without it rows contain every field except `meta` and absolute `file`; `(*)` returns all. `WHERE` can use any field, selected or not.
- Entities: `call`, `function`, `class`, `variable`, `functionDefinition` (= call + function), `*`.
- Row fields: `kind`, `lang`, `name`, `args`, `text`, `path` (relative), `file` (absolute), `line`, `column`, `endLine`, `endColumn` (1-based, columns in chars, end exclusive), `extra.<key>`.
- File metadata: `meta.path` (relative), `meta.size`, `meta.created`, `meta.modified` (ISO-8601 UTC, compare as strings: `f.meta.modified > '2026-11-01'`), `meta.mode` (`"644"`), `meta.rights` (`"rw-r--r--"`). Unix only for mode/rights; `null` when unavailable.
- Operators: `=`/`==`/`===`, `!=`/`!==`, `<`, `>`, `<=`, `>=`, `AND`/`&&`, `OR`/`||`, `NOT` (wraps the comparison: `NOT a = b`) / `!` (binds to operand), `LIKE` (`%`, `_`).
- A glob without `/` matches by file name anywhere; `.gitignore` is respected.

## MCP

`sqlang mcp` runs an MCP server over stdio with one read-only tool, `query` (`sql`, optional `cwd`, `include_text`).

```bash
cargo install --path crates/sqlang-cli
claude mcp add sqlang -- sqlang mcp
```

## Layout

| Crate | Role |
|---|---|
| `crates/sqlang-core` | Query parser, evaluator, file walker, `Language` trait, `Registry` |
| `crates/sqlang-lang-js` | JS/TS backend (oxc) |
| `crates/sqlang-cli` | `sqlang` binary; registers backends behind features |

## Adding a language

1. Create `crates/sqlang-lang-<id>` that depends on `sqlang-core`.
2. Implement `sqlang_core::Language`: `id()`, `extensions()`, `extract()` — map the language AST onto `CodeNode` with kinds `Call` / `Function` / `Class` / `Variable`. Put language-only data in `CodeNode::extra`.
3. In `crates/sqlang-cli/Cargo.toml` add an optional dependency and a `lang-<id>` feature (include it in `default`).
4. Register it in `registry()` in `crates/sqlang-cli/src/main.rs`.
5. Add an example file to `examples/<id>/` and a test to `crates/sqlang-cli/tests/`.

The core never depends on a parser, so backends stay independent.
