# SQL-lang documentation

SQL-lang queries source code as structured rows and plans reviewable source edits. Start with the [project overview](../README.md), then follow the reading path for your task.

## 1. Install and run

- [Installation](installation.md): release binaries, supported targets, checksums, source builds, minimal backend builds, and troubleshooting.
- [CLI guide](cli.md): commands, flags, compact and JSON output, shell pipelines, and exit status.
- [Distribution and updates](distribution.md): Homebrew, Cargo, standalone binaries, and `self-update`.
- [Main README](../README.md): quick start and examples across languages.

A first query:

```bash
sqlang --compact "SELECT function AS f (lang, name, path, line) LIMIT 10"
```

## 2. Read code with queries

- [Query syntax](syntax.md): SELECT, file globs, expressions, ordering, arithmetic, aggregation, JOIN, and EXPLAIN.
- [Row fields](fields.md): `name`, `args`, `generics`, positions, `text`, `meta`, `extra`, and field selection.
- [Categories and kinds](kinds.md): portable categories, language-specific kinds, metadata, and language limitations.

Examples:

```sql
-- A complete definition
SELECT function AS f (path, line, text)
FROM '*.py' WHERE f.name = 'main' LIMIT 1;

-- The twenty most common call names
SELECT call AS c (c.name, count(*) AS n)
FROM 'src/**/*.ts' GROUP BY c.name ORDER BY n DESC LIMIT 20;

-- Tests and the same-named functions
SELECT call AS t (t.args[0], t.path, f.path, f.line)
FROM '*.test.ts'
INNER JOIN function AS f IN 'src/**/*.ts' ON t.args[0] = f.name
WHERE t.name = 'test';
```

## 3. Change code safely

- [Refactoring](refactoring.md): UPDATE, DELETE, INSERT, UPSERT, semantic RENAME with SCIP, dry runs, safety checks, and recipes.
- [MCP integration](mcp.md): read-only `query` and guarded `mutate` tools for AI clients.

Every source write is a preview unless explicitly applied:

```bash
sqlang "UPDATE call AS c FROM 'src/**/*.ts' SET c.name = 'fetchUser' WHERE c.name = 'getUser'"
sqlang --write "UPDATE call AS c FROM 'src/**/*.ts' SET c.name = 'fetchUser' WHERE c.name = 'getUser'"
```

## 4. Integrate and optimize

- [MCP integration](mcp.md): client configuration, tool arguments, response formats, and token-efficient queries.
- [Name index](index.md): skip unchanged files for exact and prefix-free name lookups.
- [Cache](cache.md): reuse parsed rows, choose metadata or content validation, and understand freshness.
- [Man page](../man/sqlang.1): terminal CLI reference (`man man/sqlang.1`).

```bash
sqlang index
sqlang --index --compact "SELECT function AS f (path, line) FROM '*.rs' WHERE f.name = 'run'"
```

## 5. Evaluate and contribute

- [Benchmarks](benchmark.md): token and latency methodology, measured trade-offs, real-agent results, and reproduction.
- [Comparison with other tools](comparison.md): CodeQL, grep, ast-grep, Semgrep, tree-sitter, and LSP.
- [Architecture and language backends](languages.md): crate layout, query pipeline, and the `Language` interface.
- [Testing](testing.md): conformance, deterministic fuzzing, mutation testing, and coverage.
- [Releasing](releasing.md): GitHub Actions matrix, artifacts, checksums, and the tag procedure.
- [Changelog](../CHANGELOG.md): user-visible changes by version.

## Query reference at a glance

```text
SELECT <entity> [AS alias] [(fields)] [FROM '<glob>'[, ...]]
  [JOIN <entity> [AS alias] [IN '<glob>'] ON <expression>]
  [WHERE <expression>]
  [GROUP BY <expression>[, ...] [HAVING <expression>]]
  [ORDER BY <expression> [ASC | DESC]]
  [LIMIT n]

UPDATE <entity> AS a FROM '<glob>' SET a.field = <expression> [WHERE ...]
DELETE <entity> AS a FROM '<glob>' [WHERE ...]
INSERT INTO '<file>' [position] VALUES ('<code>'[, ...])
UPSERT <entity> INTO '<file>' VALUES ('<code>'[, ...])
RENAME <entity> AS a FROM '<glob>' [WHERE ...] TO '<new-name>'
EXPLAIN [ANALYZE] SELECT ...
```

Portable categories are `call`, `function`, `type`, `variable`, `module`, and `import`. Use `*` for all categories or a specific kind such as `class`, `method`, `struct`, `lambda`, or `constructor`.
