# Agent guide for SQL-lang

Two agents work in this repo at the same time: **Claude implements** (`crates/*/src/`), **Codex writes tests** (`crates/*/tests/`, unit tests in `#[cfg(test)]`). Read this before changing anything.

## Commands

```bash
cargo test                                   # all tests; must stay green
cargo clippy --all-targets                   # zero warnings, tests included
CARGO_TARGET_DIR=target/cov-codex cargo llvm-cov --workspace --no-fail-fast --summary-only
CARGO_TARGET_DIR=target/cov-codex cargo llvm-cov report --show-missing-lines --summary-only
```

Use your own `CARGO_TARGET_DIR` for coverage runs (`target/cov-codex`). Sharing a target dir with the other agent makes test binaries disappear mid-run.

## Navigate with SQL-lang, not grep

Build once (`cargo build --release`), then query the code base, Rust included:

```bash
B=target/release/sqlang
$B --compact "SELECT function AS f (path, line, endLine, name) FROM 'crates/**/*.rs' WHERE f.name = 'confine'"
$B --compact "SELECT method AS m (path, line, text) FROM 'crates/sqlang-lang-go/src/*.rs' WHERE m.name = 'import'"
$B --compact "SELECT function AS f (path, line, name) FROM 'crates/**/tests/*.rs' WHERE f.extra.test AND f.path LIKE '%conformance%'"
$B --compact "SELECT call AS c (path, line, args) FROM 'crates/**/src/*.rs' WHERE c.name = 'KindDef::new'"   # every declared kind
```

## Ownership and git

- **Codex:** add or change files under `tests/` and `#[cfg(test)]` modules. If a test exposes a bug in `src/`, keep the failing test and report it (file:line, input, expected vs actual) instead of changing `src/`. Exception: obvious one-line fixes, clearly described in the report.
- **Never change a test's input to make a failing invariant pass** (e.g. naming an anonymous construct so a name check passes). A failing invariant is a finding: keep the original input, mark the test `#[ignore = "bug: ..."]`, and report it.
- **Claude:** owns `src/`, docs, and `Cargo.toml`s. It may update tests when it deliberately changes behavior (and says so).
- **Stage only your own files, by path:** `git add crates/x/tests/foo.rs`. Never `git add -A` / `git commit -a`, and never leave other files staged: the other agent's `git commit` takes everything in the index.
- Git is local only: no remotes, no push.

## Test conventions

- **Temp dirs, not `examples/`,** for anything with files: `std::env::temp_dir().join(format!("sqlang-<topic>-{}-{n}", std::process::id()))`, removed in `Drop`. Files added to `examples/` change what existing `'*.ts'` / `'*.test.ts'` globs match and break unrelated tests. If you must add one, use an extension no glob targets (the JOIN fixtures use `.mts`).
- **Cross-language behavior belongs in `crates/sqlang-cli/tests/conformance.rs`:** one `Case` per language, one `#[test]` per behavior, run on all of them. Add a field to `Case` instead of writing five copies.
- **Language-specific behavior** goes in `crates/sqlang-lang-<id>/tests/`.
- Assert exact values (`assert_eq!` on names, spans, args), not just `is_some()` / non-empty. Prefer `contains_key` over `get(..).is_none()` (clippy).
- **Invariants every backend must keep (covered in conformance; extend them, never weaken):**
  - every emitted `kind` is declared in `kinds()` with the same category;
  - `text == source[start..end]`;
  - `name_span` slices exactly the name;
  - DELETE of a `stmt_span` leaves a file that passes `check()`;
  - with `names_in_source()`, every name (except `<...>` and `*`) occurs in the source;
  - `SET name` on a member call keeps the receiver;
  - imports: `name` = what is imported, `extra.local` = alias.
- SCIP tests: build the index in the test with `scip::types` + `protobuf::Message::write_to_bytes` (see `crates/sqlang-scip/tests/rename.rs`); do not require an external indexer.
- Write statements are tested as **dry runs** through `sqlang_core::plan`. Only call `apply()` inside a temp dir.
- No network, no sleeps, no dependence on test order or wall-clock time.

## Layout

| Path | What |
|---|---|
| `crates/sqlang-core` | Query parser (`query.rs`), evaluator, JOIN, write planner (`mutate.rs`, `edit.rs`), cache, `Language` trait |
| `crates/sqlang-lang-{js,py,rust,go,csharp,docker}` | Backends: AST → `CodeNode` rows |
| `crates/sqlang-scip` | SCIP index loader (`RENAME`, `extra.symbol`); core side in `sqlang-core/src/symbols.rs` |
| `crates/sqlang-cli` | `sqlang` binary: CLI (`main.rs`), MCP server (`mcp.rs`), compact output (`compact.rs`) |
| `docs/` | User docs. `docs/kinds.md` lists every kind and `extra` field per language |
| `bench/` | Token benchmarks |
