# SQL-lang

Query source code with SQL. Built for AI agents working in large codebases: one query returns exactly the code block you need, with `path:line:column`, and nothing else.

```bash
sqlang "SELECT call AS c (path, line, text) FROM '*.test.ts' WHERE c.name = 'test' AND c.args[0] = 'simple test' LIMIT 1"
```

```
// js/source.test.ts:2:1-2:58 [call] test
test('simple test', (arg) => {expect(arg).toBeDefined()})
```

## Why: context tokens per task

Measured on [vite](https://github.com/vitejs/vite) (615 `.ts` files). "grep + Read" is what an agent typically does: grep to locate, then read the file.

| Task | grep + Read file | grep + Read 60 lines | SQL-lang (MCP) |
|---|---:|---:|---:|
| Show a test by name | 1 907 | 299 | **229** |
| Show a function definition | 22 970 | 653 | **149** |
| Find all call sites | 4 214 | 4 214 | **3 767** |
| List tests in a file | 1 871 | **153** | 293 |
| **Total** | 30 962 | 5 319 | **4 438** |

SQL-lang also needs one call per task instead of two, and returns no grep false positives. Method, caveats and how to reproduce: [docs/benchmark.md](docs/benchmark.md).

## Install

```bash
cargo install --path crates/sqlang-cli
claude mcp add sqlang -- sqlang mcp     # optional: MCP server for Claude Code
```

## Syntax at a glance

```
SELECT <entity> [AS alias] [(field, ...)] FROM '<glob>'[, ...] [WHERE <expr>] [ORDER BY <expr> [ASC|DESC]] [LIMIT n]
```

- **Entities:** portable categories `call`, `function`, `type`, `variable`, `module`, or a language kind such as `class`, `interface`, `method`, `struct` ([kinds](docs/kinds.md))
- **Fields:** `kind`, `category`, `lang`, `name`, `args`, `generics`, `text`, `path`, `line`, `column`, `endLine`, `endColumn`, `extra.*`, `meta.*` (size, created, modified, mode, rights)
- **Operators:** `=` `!=` `<` `>` `<=` `>=` `LIKE` `AND` `OR` `NOT`, plus JS forms `===` `&&` `||` `!`
- **Field list** `(name, path, line)` picks what comes back. The default is everything except `meta`.

## Languages

The default CLI build supports JS/TS, Python (`.py`, `.pyi`), and Dockerfiles
(`Dockerfile`, `Containerfile`, their named variants, and `.dockerfile`).

```bash
sqlang "SELECT function AS f (path, line, text) FROM '*.py' WHERE f.name = 'main'"
sqlang "SELECT stage AS s (path, name) FROM 'Dockerfile*'"
```

Dockerfile queries return `stage` (FROM), `variable` (ARG/ENV), and
`instruction` (other directives). Dockerfile write statements are disabled.

## Documentation

| | |
|---|---|
| [Syntax](docs/syntax.md) | Grammar, operators, globs, errors |
| [Kinds](docs/kinds.md) | Categories vs language kinds, cross-language naming, generics |
| [Fields](docs/fields.md) | Row fields, `args` conventions, metadata, field selection |
| [Cache](docs/cache.md) | `--cache` like eslint, when it helps (measured) |
| [MCP](docs/mcp.md) | Agent setup, the `query` tool, writing cheap queries |
| [Languages](docs/languages.md) | Architecture, adding a language backend |
| [Benchmark](docs/benchmark.md) | Token measurements and reproduction |
| [Comparison](docs/comparison.md) | vs CodeQL, ast-grep, Semgrep, grep, LSP |

## Development

```bash
cargo test                    # unit + end-to-end + MCP tests
cargo clippy --all-targets
cargo bench -p sqlang-lang-js --bench traversal  # runtime scaling
./bench/run.sh                # token benchmark (needs: pip install tiktoken)
```

| Crate | Role |
|---|---|
| `crates/sqlang-core` | Query engine, `Language` trait. No parser dependency |
| `crates/sqlang-lang-js` | JS / TS backend ([oxc](https://oxc.rs)) |
| `crates/sqlang-lang-py` | Python backend (tree-sitter) |
| `crates/sqlang-lang-docker` | Dockerfile / Containerfile backend |
| `crates/sqlang-cli` | `sqlang` binary: CLI and `sqlang mcp` |
