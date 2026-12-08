# SQL-lang

**Query and refactor source code with SQL.** SQL-lang turns functions, calls, types, variables, imports, and other syntax-tree nodes into rows. It is designed for developers and AI agents that need precise code and locations without loading entire files.

```bash
sqlang --compact "SELECT function AS f (path, line, text)
                  FROM 'src/**/*.ts' WHERE f.name = 'getUser'"
```

```text
1 rows

src/api.ts:12
export function getUser(id: string) {
  return http.get(id);
}
```

SQL-lang is syntactic by default: no compilation, project database, or language server is required. For compiler-aware cross-file renaming, it can consume a SCIP index.

## Contents

- [Why SQL-lang](#why-sql-lang)
- [Installation](#installation)
- [Quick start](#quick-start)
- [Query examples](#query-examples)
- [Safe refactoring](#safe-refactoring)
- [Supported languages](#supported-languages)
- [Use with AI agents](#use-with-ai-agents)
- [Performance and token usage](#performance-and-token-usage)
- [Documentation](#documentation)
- [Development](#development)

## Why SQL-lang

Text search is excellent for finding a string, but it does not know whether that string is a function, a method call, an import, or a comment. SQL-lang adds structure while keeping the workflow as simple as running `grep`.

- **Return exactly the code you need.** Select `text` for a complete definition or only `path`, `line`, and `column` for locations.
- **Use familiar queries.** Filter, sort, aggregate, and join code rows with a compact SQL dialect.
- **Work across languages.** Portable categories such as `function`, `call`, and `type` have the same meaning in TypeScript, Python, Rust, Go, C#, Java, Kotlin, C, and C++.
- **Refactor with a review step.** Writes are dry runs by default and produce a unified diff. Apply them only after reviewing the result.
- **Reduce agent context.** Compact output avoids unrelated lines, duplicated JSON fields, and guessed read windows.
- **Start immediately.** Point the CLI at a repository; there is no database to create or build to run.

SQL-lang is not a type checker, data-flow analyzer, linter, or replacement for compiler-backed “find all references.” See [Choosing a tool](docs/comparison.md) for the trade-offs.

## Installation

### Homebrew (macOS and Linux)

```bash
brew trust vitalics/tap
brew install vitalics/tap/sqlang
sqlang help
```

### Cargo

```bash
cargo install sqlang-cli --locked
sqlang help
```

### Prebuilt binaries

Binaries are attached to [GitHub Releases](https://github.com/vitalics/sqlang/releases). Each release contains macOS (Intel and Apple Silicon), Linux (x86_64 and ARM64), and Windows (x86_64) archives plus `SHA256SUMS`.

### macOS and Linux

Download the archive for your platform, extract it, and put `sqlang` on your `PATH`. For example, on Apple Silicon:

```bash
curl -LO https://github.com/vitalics/sqlang/releases/latest/download/sqlang-v0.2.0-aarch64-apple-darwin.tar.gz
tar -xzf sqlang-v0.2.0-aarch64-apple-darwin.tar.gz
install sqlang /usr/local/bin/sqlang
sqlang help
```

Replace `v0.2.0` and `aarch64-apple-darwin` with the release and target you need. See [Installation](docs/installation.md) for every target, checksum verification, Windows instructions, and troubleshooting.

### Build from source

Install a current stable [Rust toolchain](https://rustup.rs/), then:

```bash
git clone https://github.com/vitalics/sqlang.git
cd sqlang
cargo install --locked --path crates/sqlang-cli
sqlang help
```

## Updating

Standalone binary installations can update themselves:

```bash
sqlang self-update --check       # check without downloading
sqlang self-update               # install the latest release
sqlang self-update --version v0.2.0
```

The updater verifies the archive against the release's SHA-256 checksum before replacing the executable. Use `brew upgrade sqlang` for Homebrew or `cargo install sqlang-cli --locked --force` for Cargo installations. See [Distribution and updates](docs/distribution.md).

## Quick start

Run commands from the root of the repository you want to inspect.

### Find a definition

```bash
sqlang --compact "SELECT function AS f (path, line, text)
                  FROM '*.py' WHERE f.name = 'main' LIMIT 1"
```

The field list controls what comes back. Use `text` when you want source code; omit it when locations are enough.

### Find direct and method calls

```bash
sqlang --compact "SELECT call AS c (path, line, column)
                  FROM 'src/**/*.ts'
                  WHERE c.name = 'getUser' OR c.extra.method = 'getUser'"
```

`name` contains the complete callee, such as `client.users.getUser`. `extra.method` contains its final segment, such as `getUser`.

### Search every supported language

`FROM` is optional for `SELECT`. These queries inspect all supported, non-ignored source files below the current directory:

```bash
sqlang --compact "SELECT function AS f (lang, name, path, line)
                  WHERE f.name = 'parse'"
sqlang --compact "SELECT type AS t (lang, kind, name, path, line)
                  WHERE t.name = 'User'"
```

### Get machine-readable output

```bash
sqlang --json "SELECT function AS f (name, path, line, args)
               FROM '*.rs' WHERE f.extra.test"
```

Use `--compact` for token-efficient text, `--json` for scripts, or neither for human-oriented source output. See the [CLI guide](docs/cli.md).

## Query examples

### Find tests

```sql
SELECT function AS f (path, line, name)
FROM 'crates/**/*.rs'
WHERE f.extra.test
ORDER BY f.path, f.line;
```

```sql
SELECT call AS c (path, line, args[0])
FROM '*.test.ts'
WHERE c.name IN ('test', 'it') AND c.args[0] LIKE '%authentication%';
```

### Inspect declarations and generics

```sql
SELECT type AS t (lang, kind, name, generics, path, line)
WHERE t.generics.length > 0
ORDER BY t.path, t.line;
```

```sql
SELECT class AS c (name, extra.base, path, line)
FROM '*.{cpp,hpp}'
WHERE c.name = 'Parser';
```

### Aggregate code rows

```sql
SELECT call AS c (c.name, count(*) AS calls)
FROM 'src/**/*.ts'
GROUP BY c.name
ORDER BY calls DESC
LIMIT 20;
```

```sql
SELECT function AS f (
  path,
  count(*) AS functions,
  max(f.endLine - f.line) AS longest
)
FROM 'src/**/*.py'
GROUP BY f.path
HAVING functions > 20
ORDER BY longest DESC;
```

### Join calls with definitions

```sql
SELECT call AS c (c.name, c.path, c.line, f.path, f.line)
FROM 'src/**/*.ts'
INNER JOIN function AS f IN 'src/**/*.ts' ON c.name = f.name
WHERE f.name = 'normalizePath';
```

A `LEFT JOIN` can produce name-based dead-code candidates. Always review them: syntax alone does not resolve dynamic references, re-exports, reflection, or external callers.

```sql
SELECT function AS f (f.name, f.path, f.line)
FROM 'src/**/*.ts'
LEFT JOIN call AS c ON c.name = f.name
WHERE c IS NULL;
```

### Explain a query

```bash
sqlang "EXPLAIN ANALYZE SELECT function AS f (path, line)
                        FROM 'src/**/*.rs' WHERE f.name = 'run' LIMIT 1"
```

`EXPLAIN` shows the plan without reading source files. `EXPLAIN ANALYZE` also reports file and row counts, prefiltering, index usage, join strategy, and timings.

The complete grammar and more examples are in [Query syntax](docs/syntax.md). Fields are documented in [Row fields](docs/fields.md), and entity names in [Categories and kinds](docs/kinds.md).

## Safe refactoring

`UPDATE`, `DELETE`, `INSERT`, `UPSERT`, and `RENAME` are **dry runs by default**.

### Rename matching syntax nodes

```bash
sqlang "UPDATE call AS c FROM 'src/**/*.ts'
        SET c.name = 'fetchUser'
        WHERE c.name = 'getUser' OR c.extra.method = 'getUser'"
```

Review the diff, then apply exactly the same statement with `--write`:

```bash
sqlang --write "UPDATE call AS c FROM 'src/**/*.ts'
                SET c.name = 'fetchUser'
                WHERE c.name = 'getUser' OR c.extra.method = 'getUser'"
```

A call rename preserves the receiver: `this.repo.getUser(id)` becomes `this.repo.fetchUser(id)`.

### Replace, insert, or remove code

```sql
UPDATE function AS f
FROM 'src/math.ts'
SET f.text = 'export function add(a: number, b: number) {\n  return a + b;\n}'
WHERE f.name = 'add';
```

```sql
INSERT INTO 'src/math.ts'
AFTER (SELECT function AS f WHERE f.name = 'add')
VALUES ('export function sub(a: number, b: number) {\n  return a - b;\n}');
```

```sql
UPSERT function INTO 'src/math.ts'
VALUES ('export function add(a: number, b: number) {\n  return a + b;\n}');
```

```sql
DELETE call AS c FROM 'src/**/*.ts' WHERE c.name = 'console.log';
```

Before writing, SQL-lang rejects overlapping edits, unsafe paths, stale files, and changes that introduce syntax errors. Name-based updates do **not** prove that two same-named symbols are related. For semantic renaming, generate a SCIP index and use `RENAME`:

```bash
rust-analyzer scip .
sqlang --scip index.scip "RENAME function AS f FROM 'src/util.rs'
                          WHERE f.name = 'get_user' TO 'fetch_user'"
sqlang --scip index.scip --write "RENAME function AS f FROM 'src/util.rs'
                                  WHERE f.name = 'get_user' TO 'fetch_user'"
```

See [Refactoring](docs/refactoring.md) for statement rules, safety checks, SCIP indexers, and recipes.

## Supported languages

| Language | File patterns | Examples of queryable rows | Writes |
|---|---|---|---|
| JavaScript / TypeScript | `.js .mjs .cjs .jsx .ts .mts .cts .tsx` | Functions, arrows, methods, classes, interfaces, enums, calls, variables, imports, exports | Yes |
| Python | `.py .pyi` | Functions, methods, classes, lambdas, calls, assignments, imports | Yes |
| Rust | `.rs` | Functions, methods, structs, traits, enums, impls, macros, calls, imports | Yes |
| Go | `.go` | Functions, methods, structs, interfaces, fields, calls, imports | Yes |
| C# | `.cs .csx` | Types, methods, constructors, properties, events, operators, calls | Yes |
| Java | `.java` | Classes, records, methods, constructors, annotations, `new`, calls | Yes |
| Kotlin | `.kt .kts` | Classes, objects, functions, properties, lambdas, calls, imports | Yes |
| C | `.c .h` | Functions and prototypes, structs, unions, enums, typedefs, macros, includes | Yes |
| C++ | `.cpp .cc .cxx .c++ .hpp .hh .hxx .h++` | Classes, templates, methods, constructors, operators, lambdas, namespaces | Yes |
| Dockerfile | `Dockerfile`, `Containerfile`, variants, `.dockerfile` | Stages, variables, instructions | No |

A plain `.h` is treated as C except inside a C++ include tree. C and C++ are parsed without running the preprocessor; macro-heavy headers can therefore produce incomplete nesting information. Language-specific fields and limitations are listed in [Categories and kinds](docs/kinds.md).

Examples across languages:

```bash
sqlang --compact "SELECT struct AS s (name, path, line) FROM '*.rs'"
sqlang --compact "SELECT method AS m (name, extra.receiver, path, line) FROM '*.go'"
sqlang --compact "SELECT function AS f (name, extra.returns, path, line) FROM '*.c'"
sqlang --compact "SELECT constructor AS c (name, args, path, line) FROM '*.cpp'"
sqlang --compact "SELECT stage AS s (name, path, line) FROM 'Dockerfile*'"
```

## Use with AI agents

### Shell instructions

For agents that already have shell access, add the built-in cheat sheet to their instructions:

```bash
sqlang agents-md >> AGENTS.md
# Or, for Claude Code:
sqlang agents-md >> CLAUDE.md
```

This avoids MCP tool-schema overhead. For Claude Code, the generated instructions also show the optional permission `Bash(sqlang:*)`.

### MCP server

```bash
claude mcp add sqlang -- sqlang mcp
```

Generic MCP configuration:

```json
{
  "mcpServers": {
    "sqlang": {
      "command": "sqlang",
      "args": ["mcp"]
    }
  }
}
```

The server exposes `query` for read-only statements and `mutate` for dry-run or applied refactoring. See [MCP integration](docs/mcp.md) for arguments, response formats, caching, and semantic indexes.

## Performance and token usage

SQL-lang narrows directory walks to each glob's literal prefix, parses files in parallel, skips files that cannot contain an exact requested name, and stops early for an unordered `LIMIT`.

Optional acceleration:

```bash
# Persistent extracted rows for unchanged files
sqlang --cache "SELECT function AS f (path, line) FROM '*.py' WHERE f.extra.async"

# Name index: eligible name filters skip unchanged files without reading them
sqlang index
sqlang --index "SELECT method AS m (path, line) FROM '*.cs' WHERE m.name = 'GetAccount'"
```

On the measured repositories, returning a specific definition or test used roughly **1.5–7× fewer tokens** than grep followed by guessed file windows. Flat lists of matching lines can be equally cheap or cheaper with grep. In a real agent session, the number of turns often matters more than output size. The full methodology, negative results, and reproduction commands are in [Benchmarks](docs/benchmark.md); cache and index trade-offs are in [Cache](docs/cache.md) and [Name index](docs/index.md).

## Documentation

### Getting started

- [Installation](docs/installation.md) — binaries, source builds, checksums, PATH setup.
- [CLI guide](docs/cli.md) — commands, flags, output formats, shell scripting, exit codes.
- [Distribution and updates](docs/distribution.md) — Homebrew, Cargo, standalone updates, and updater safety.
- [Query syntax](docs/syntax.md) — SELECT, expressions, JOIN, aggregation, EXPLAIN.
- [Query cookbook](#query-examples) — common examples; language-specific details are under [Kinds](docs/kinds.md).

### Reference

- [Row fields](docs/fields.md) — names, arguments, positions, metadata, and `extra.*`.
- [Categories and kinds](docs/kinds.md) — portable entities and every language's kinds.
- [Refactoring](docs/refactoring.md) — writes, dry runs, safety, SCIP rename.
- [MCP integration](docs/mcp.md) — AI-agent tools and protocol behavior.
- [Man page](man/sqlang.1) — terminal manual (`man man/sqlang.1`).

### Operations and internals

- [Name index](docs/index.md) and [Cache](docs/cache.md) — performance options and freshness.
- [Architecture and language backends](docs/languages.md) — engine pipeline and backend development.
- [Benchmarks](docs/benchmark.md) and [Tool comparison](docs/comparison.md) — measured results and alternatives.
- [Testing](docs/testing.md) — conformance, fuzzing, mutation testing, coverage.
- [Releasing](docs/releasing.md) — tag-driven GitHub Actions builds and artifacts.

The [documentation index](docs/README.md) provides the same material as a reading path.

## Development

```bash
cargo test --workspace --offline
cargo clippy --workspace --all-targets --offline -- -D warnings
cargo fmt --all -- --check
```

The workspace separates the query engine, language backends, SCIP support, and CLI:

| Crate | Responsibility |
|---|---|
| `crates/sqlang-core` | Parser, evaluator, joins, planner, cache, indexes, `Language` trait |
| `crates/sqlang-lang-*` | Language ASTs mapped to common code rows |
| `crates/sqlang-scip` | SCIP loading and symbol-aware rename |
| `crates/sqlang-cli` | `sqlang` CLI and MCP server |

Contributions should preserve cross-language invariants and include focused tests. See [Testing](docs/testing.md) and [Adding a language](docs/languages.md#adding-a-language).

## License and changes

SQL-lang is available under the [MIT License](LICENSE). See the [changelog](CHANGELOG.md) for release history.
