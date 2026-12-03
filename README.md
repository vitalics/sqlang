# SQL-lang

Query and refactor source code with SQL. Built for AI agents working in large codebases: one query returns exactly the code you need, with `path:line:column`, and write statements change code with a reviewable diff.

```bash
sqlang --compact "SELECT function AS f (path, line, text) FROM '*.ts' WHERE f.name = 'getUser'"
```

```
1 rows

src/api.ts:12
export function getUser(id: string) {
  return http.get(id);
}
```

```bash
# rename a function, its calls, imports and re-exports: dry run first, then --write
sqlang "UPDATE * AS x FROM 'src/**/*.ts' SET x.name = 'fetchUser'
        WHERE (x.name = 'getUser' OR x.extra.method = 'getUser')
          AND x.kind IN ('function', 'method', 'call', 'import', 'export')"
```

## Why: context tokens per task

Agents today locate code with grep, then read a window around the hit. Measured against that on 4 JS/TS repos (19–5 105 files) with random targets, MCP compact output:

| Task | vs grep + Read 50-line windows | vs ideal grep + Read of exactly the block | Tool calls |
|---|---:|---:|---|
| Show a function | **2.8–6.3×** fewer tokens | 2.2–5.0× | 1 instead of 2 |
| Show a test | **2.1–7.2×** fewer | 1.5–5.8× | 1 instead of 2–2.4 |
| Where is X called | — | 0.65–1.95× | 1 vs 1 |
| List tests in a file | — | 0.71–1.76× | 1 vs 1 |

Those numbers are **per answer**. A real agent loop adds a different cost: every turn re-sends ~20–30k tokens of system prompt, so *turns* decide the price of a task. Measured with Claude Code + Sonnet 5 on the same questions ([details](docs/benchmark.md#real-agent-bench_llm_benchpy-probe)):

| Task | grep agent | sqlang via shell (`sqlang agents-md`) | sqlang via MCP |
|---|---|---|---|
| Show a definition / a test | 2 turns | **2 turns** (4 of 4 runs), slightly fewer tokens | 3 turns (tool-loading turn) |
| List every call site | 2 turns | 2–5 turns: the agent re-checks with grep | 4–5 turns |

**Conclusion.**

- **Use SQL-lang to find and show specific code** (a definition, a test, a type, a block in a big file). It answers in one call and costs the same turns as grep, with fewer tokens per answer: 1.5–7× fewer in simulated runs, more on big files.
- **Use it for what grep cannot do:** precise matches (no comments, strings or imports; multi-line calls), JOIN (dead code, tests ↔ functions), refactoring with a reviewed diff, semantic RENAME.
- **Do not expect savings when listing every occurrence.** Grep output is already compact, and today's models re-check an unfamiliar tool's complete answer with grep anyway.
- **In Claude Code, prefer the shell over MCP:** `sqlang agents-md >> CLAUDE.md`. It needs no tool schema and no tool-loading turn. Use MCP for clients without a shell.

On Rust, Go, Python and C# the simulated savings are higher than on JS/TS (1.7–2.1× in total against an ideal grep agent, all four tasks; [details](docs/benchmark.md#other-languages-bench_repopy---lang-rustgopycs)).

## Install

```bash
cargo install --path crates/sqlang-cli
claude mcp add sqlang -- sqlang mcp     # MCP server: tools `query` (read-only) and `mutate`
man man/sqlang.1                        # command manual from this checkout
sqlang help                             # built-in command summary
```

## Syntax at a glance

```
SELECT <entity> [AS a] [(field, ...)] FROM '<glob>'[, ...]
  [[INNER | LEFT | RIGHT | FULL] JOIN <entity> AS b [IN '<glob>'] ON <expr>]
  [WHERE <expr>] [ORDER BY <expr> [ASC|DESC]] [LIMIT n]

UPDATE <entity> AS a FROM '<glob>' SET a.name | a.text = '<value>' [WHERE ...] [LIMIT n]
DELETE <entity> AS a FROM '<glob>' [WHERE ...]
INSERT INTO '<file>' [AT START | AT END | BEFORE (SELECT ...) | AFTER (SELECT ...)] VALUES ('<code>', ...)
UPSERT <entity> INTO '<file>' VALUES ('<code>', ...)
RENAME <entity> AS a FROM '<glob>' [WHERE ...] TO '<new>'      -- with --scip index.scip
EXPLAIN [ANALYZE] SELECT ...                                    -- plan, file / row counts, timings
SELECT call AS c (c.name, count(*) AS n) GROUP BY c.name ORDER BY n DESC   -- aggregates
```

- **Entities:** categories `call`, `function`, `type`, `variable`, `module`, `import`, or a language kind (`class`, `interface`, `method`, `arrow`, `export`, ...). See [kinds](docs/kinds.md).
- **Fields:** `kind`, `category`, `lang`, `name`, `args`, `generics`, `text`, `path`, `line`, `column`, `endLine`, `endColumn`, `extra.*`, `meta.*`. A field list such as `(path, line, args[0])` picks what comes back; the default is everything except `meta`.
- **Operators:** `=` `!=` `<` `>` `<=` `>=` `LIKE` `NOT LIKE` `IN (...)` `NOT IN (...)` `IS [NOT] NULL` `AND` `OR` `NOT`, plus the JS forms `===` `&&` `||` `!`.
- **RENAME** rewrites every occurrence of one *symbol* from a SCIP index (rust-analyzer, scip-typescript, scip-python, scip-go, scip-dotnet): no same-name collisions, uses as values included. See [refactoring](docs/refactoring.md#rename-by-meaning-not-by-name-scip).
- **Writes are dry runs** that print a diff; `--write` (CLI) or `apply: true` (MCP) applies them. Edits that would break syntax, overlap, or touch anything outside the working directory, `.git/` or non-source files are refused. See [refactoring](docs/refactoring.md).

## Languages

| Language | Files | Queries | Writes |
|---|---|---|---|
| JS / TS | `.js .mjs .cjs .jsx .ts .mts .cts .tsx` | yes | yes |
| Python | `.py .pyi` | yes | yes |
| Rust | `.rs` | yes (calls inside macros too, `extra.inMacro`) | yes |
| Go | `.go` | yes (`TestX` in `_test.go` → `extra.test`) | yes |
| C# | `.cs .csx` | yes (`[Fact]`, `[Test]`, ... → `extra.test`) | yes |
| Java | `.java` | yes (`@Test` → `extra.test`; `new` rows for object creation) | yes |
| Kotlin | `.kt .kts` | yes (`@Test` → `extra.test`; `object`, `suspend`, `data`) | yes |
| Dockerfile | `Dockerfile`, `Containerfile`, variants, `.dockerfile` | `stage`, `variable`, `instruction` | no |

```bash
sqlang "SELECT function AS f (path, line, text) FROM '*.py' WHERE f.name = 'main'"
sqlang "SELECT stage AS s (path, name) FROM 'Dockerfile*'"
sqlang "SELECT function AS f (path, line, name) FROM 'src/**/*.rs' WHERE f.extra.test"
```

## Documentation

| | |
|---|---|
| [Syntax](docs/syntax.md) | Grammar, operators, JOIN, globs, errors |
| [Man page](man/sqlang.1) | CLI synopsis, flags, exit status, and examples (`man man/sqlang.1`) |
| [Refactoring](docs/refactoring.md) | UPDATE / DELETE / INSERT / UPSERT, safety checks, recipes |
| [Kinds](docs/kinds.md) | Categories vs language kinds, cross-language naming, generics |
| [Fields](docs/fields.md) | Row fields, `args` conventions, metadata, field selection |
| [MCP](docs/mcp.md) | Agent setup, `query` and `mutate`, compact output |
| [Index](docs/index.md) | `sqlang index` + `--index`: 2.8× faster name queries on a 4.4k-file C# repo |
| [Cache](docs/cache.md) | `--cache` like eslint, when it helps (measured) |
| [Languages](docs/languages.md) | Architecture, adding a language backend |
| [Benchmark](docs/benchmark.md) | Token measurements and reproduction |
| [Comparison](docs/comparison.md) | vs CodeQL, ast-grep, Semgrep, grep, LSP |
| [Testing](docs/testing.md) | Deterministic fuzz cases, mutation testing, and coverage commands |

## Development

```bash
cargo test                    # unit + end-to-end + MCP tests
cargo clippy --all-targets
cargo bench -p sqlang-lang-js --bench traversal       # runtime scaling
python3 bench/bench_repo.py <repo> target/release/sqlang  # token benchmark (pip install tiktoken)
cargo test -p sqlang-core --test query_fuzz             # 2,768 reproducible parser mutations
cargo test -p sqlang-cli --test explain_properties      # generated EXPLAIN ANALYZE invariants
```

For code mutation runs with `cargo-mutants`, commands and interpretation are in [Testing](docs/testing.md). `EXPLAIN ANALYZE` prints the plan plus file and row counts; `EXPLAIN` prints the plan without scanning files. See [syntax](docs/syntax.md#explain-and-explain-analyze).

| Crate | Role |
|---|---|
| `crates/sqlang-core` | Query engine, JOIN, write planner, `Language` trait. No parser dependency |
| `crates/sqlang-lang-js` | JS / TS backend ([oxc](https://oxc.rs)) |
| `crates/sqlang-lang-py` | Python backend (tree-sitter) |
| `crates/sqlang-lang-rust` | Rust backend (tree-sitter) |
| `crates/sqlang-lang-go` | Go backend (tree-sitter) |
| `crates/sqlang-lang-csharp` | C# backend (tree-sitter) |
| `crates/sqlang-lang-java` | Java backend (tree-sitter) |
| `crates/sqlang-lang-kotlin` | Kotlin backend (tree-sitter-kotlin-ng) |
| `crates/sqlang-lang-docker` | Dockerfile / Containerfile backend |
| `crates/sqlang-scip` | Reads SCIP indexes for `RENAME` and `extra.symbol` |
| `crates/sqlang-cli` | `sqlang` binary: CLI and `sqlang mcp` |

## License

MIT, see [LICENSE](LICENSE). Changes: [CHANGELOG.md](CHANGELOG.md).
