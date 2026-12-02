# SQL-lang documentation

| Page | What's inside |
|---|---|
| [syntax.md](syntax.md) | Query grammar, entities, operators, globs, errors |
| [sqlang(1)](../man/sqlang.1) | Terminal manual for the CLI (`man man/sqlang.1`) |
| [refactoring.md](refactoring.md) | UPDATE / DELETE / INSERT / UPSERT, dry run, safety checks |
| [kinds.md](kinds.md) | Categories vs language kinds (class, struct, trait...), generics |
| [fields.md](fields.md) | Row fields, positions, file metadata, field selection |
| [index.md](index.md) | `sqlang index` / `--index`: name queries skip unchanged files unread |
| [cache.md](cache.md) | `--cache` (eslint-style), strategies, measured speed |
| [mcp.md](mcp.md) | Using SQL-lang from an AI agent over MCP |
| [languages.md](languages.md) | Architecture and how to add a new language |
| [benchmark.md](benchmark.md) | Token cost vs grep + file reads, how to reproduce |
| [comparison.md](comparison.md) | SQL-lang vs CodeQL, Semgrep, ast-grep, grep |
| [testing.md](testing.md) | Reproducible fuzz tests, mutation testing, coverage |

Quick start:

```bash
cargo install --path crates/sqlang-cli
sqlang "SELECT function AS f (path, line, text) FROM 'source.test.ts' WHERE f.name = 'helper' LIMIT 1"
```
