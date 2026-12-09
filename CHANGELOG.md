# Changelog

## 0.2.1 — 2026-12-09

### Refactoring
- JS/TS class properties are queryable as `field` rows with `static`, `readonly`, `private`, and type-annotation metadata, including `accessor`, `#private`, decorated, and `declare` fields.
- `UPDATE ... SET text` on a single-specifier JS/TS import replaces the whole declaration; multi-specifier imports return a clear error instead of invalid syntax.
- `UPDATE` and `UPSERT` replacement text with a leading doc comment replaces attached old doc comments instead of duplicating them. JS/TS, Rust, Python, and Go doc comments are supported.
- Zero-match `UPDATE`, `DELETE`, and query-based `RENAME` fail with `0 rows matched` (CLI exit code 1; MCP tool error). Identical edits report `matched N rows, result identical`.

### Verification
- Added libFuzzer targets for JS extraction, UPSERT round trips, and query parsing, plus a 256-case UPSERT property test and diff-scoped mutation testing.

## 0.2.0 — 2026-12-08

### Distribution and updates
- `sqlang self-update` installs the latest GitHub release for the current platform; `--check` only reports availability and `--version <tag>` selects a release.
- Downloads are limited in size, verified against the release's `SHA256SUMS`, unpacked in memory, and installed with an atomic executable replacement. Failed downloads or checksum mismatches leave the current binary untouched.
- Standalone binaries are available for macOS, Linux, and Windows. Package-manager installations use `brew upgrade` or `cargo install --force` instead.
- Added crates.io package metadata and versioned workspace dependencies.
- Added the `vitalics/tap` Homebrew formula.

## 0.1.0 — 2026-12-08

First version.

### Queries
- `SELECT <entity> [AS a] [(fields)] FROM '<glob>' [WHERE] [ORDER BY] [LIMIT]` over JS/TS (oxc), Python, Rust, Go, C#, Java, Kotlin, C, C++ (tree-sitter) and Dockerfiles.
- Imports in every code backend: one `import` row per name. `name` = what is imported, `extra.local` = the alias, the same in every language.
- C: functions, structs, unions, enums, typedefs, variables / fields, calls, `#define` and `#include`.
- C++: classes and templates, methods, constructors, destructors, operators, lambdas, namespaces, aliases and `new` expressions.
- More constructs: Python decorators / `async` / base classes, Go struct fields and interface methods, Rust `macro_rules!`, C# events, indexers, operators and destructors.
- Test detection (`extra.test`): Rust `#[test]`, Go `TestX` in `_test.go`, C# `[Fact]` / `[Test]` / ..., Python `def test_*`.
- Portable categories (`call`, `function`, `type`, `variable`, `module`, `import`) and language kinds (`class`, `interface`, `method`, `arrow`, `import`, `export`, ...).
- Fields: positions (`path:line:col`), `args` (callbacks as `<fn>`), `generics`, `extra.*`, file `meta.*`; field lists with index segments (`args[0]`).
- Operators: comparisons, `LIKE` / `NOT LIKE`, `IN` / `NOT IN`, `IS [NOT] NULL`, `AND` / `OR` / `NOT`.
- `GROUP BY` / `HAVING` with `count`, `min`, `max`, `sum`, `avg` (also over JOINs); arithmetic `+ - * /`.
- `INNER` / `LEFT` / `RIGHT` / `FULL OUTER JOIN` with hash joins for equality `ON`.

- `EXPLAIN [ANALYZE] SELECT ...`: entity resolution, glob matching, prefilter, pushdown, join strategy; with ANALYZE file / row funnels and walk / scan / sort / join timings.

### Refactoring
- `UPDATE ... SET name | text | local | args[N]` (`args[N]` edits one argument / parameter; `local` renames an import alias; `SET name` on a call renames only the last callee segment: receivers are kept), `DELETE`, `INSERT INTO ... [AT START | AT END | BEFORE | AFTER (SELECT ...)]`, `UPSERT`.
- Dry run with a unified diff by default; `--write` / MCP `apply: true` to write.
- Refused: edits that overlap, break syntax (parser and semantic early errors), go stale, or target paths outside the working directory, inside `.git/`, or without a language backend.

- `RENAME <entity> ... TO '<new>'` / `RENAME SYMBOL '...' TO '...'` with `--scip index.scip`: semantic rename of one symbol across files; refuses on an out-of-date index. Rows get `extra.symbol` / `extra.definition`. Checked live with rust-analyzer, scip-typescript, scip-python, scip-go (typed `single_line_range` read) and scip-dotnet.

### Agents
- `sqlang agents-md`: CLAUDE.md / AGENTS.md section for using sqlang through the shell (no MCP overhead).
- Result headers state coverage for name queries (`complete: direct calls and member calls ...`, or what is not included).
- `sqlang mcp`: `query` (read-only) and `mutate` tools; compact text output by default (`format: json` available); about 620 `cl100k_base` tokens of tool descriptions in the current schema.
- Token benchmark on random targets: `bench/bench_repo.py`.

### Performance
- Faster expression evaluation (member paths resolved by reference, no row copies) and JOIN (sides carry only the fields expressions read; text sliced only for result rows; hash-matched ON not re-evaluated): vite JOIN 238 → 106 ms.
- The name index refreshes itself: files a query re-parses (new / changed) are written back after the query; deleted files are dropped.
- Persistent name index (`sqlang index`, `--index`): name / `extra.method` queries skip unchanged files without reading them; stale or new files are scanned as usual. C# 4.4k files: 230 → 83 ms.
- Parallel directory walk limited to each glob's literal prefix (`src/**/*.ts` walks `src/` only); JOIN sides share one walk. vite: 2.3× faster on a subdirectory glob, −21% on `'*.ts'`, −28% on a JOIN.
- Parallel parsing (rayon); `LIMIT` stops early; files that cannot match `WHERE x.name = ...` are not parsed.
- Opt-in `--cache` (eslint-style, `metadata` / `content` strategies).
