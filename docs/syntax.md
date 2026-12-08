# Query syntax

```
SELECT <entity> [AS alias] [(field, ...)]
[FROM '<glob>' [, '<glob>' ...]]          -- default: every source file
[[INNER | LEFT [OUTER] | RIGHT [OUTER] | FULL [OUTER]] JOIN <entity> [AS b] [IN '<glob>', ...] ON <expr>] ...
[WHERE <expr>]
[GROUP BY <expr>, ... [HAVING <expr>]]     -- with aggregates in the field list
[ORDER BY <expr> [ASC | DESC]]
[LIMIT <n>]

EXPLAIN [ANALYZE] SELECT ...
```

Keywords are case-insensitive. A trailing `;` is allowed. `-- comment` runs to end of line. Strings use `'`, `"` or `` ` ``. Escapes: `\n`, `\t`, `\r`, and `\` before any other character takes it literally (`\'`, `\\`).

Write statements (UPDATE, DELETE, INSERT, UPSERT) are described in [refactoring.md](refactoring.md).

## Entities

An entity is either a portable **category** or a language-specific **kind**. Details and the per-language table are in [kinds.md](kinds.md).

| Entity | Matches |
|---|---|
| `call` | Calls: `test('x', ...)`, `a.b.c()` |
| `function` | Every callable definition: functions, methods, arrows |
| `type` | Every type definition: class, interface, enum, type alias (struct, trait... in other languages) |
| `variable` | Variable declarators (`const x = ...`, destructuring included) |
| `module` | Namespaces, ambient modules |
| `functionDefinition` | `call` + `function` (alias: `functionDefenition`) |
| `*` | All categories |
| a kind | One language-specific kind. JS / TS: `function`, `arrow`, `method`, `class`, `interface`, `enum`, `typeAlias`, `variable`, `namespace`, `module` |

Without `AS`, the alias is the entity name: `SELECT call FROM '*.ts' WHERE call.name = 'test'`.

## FROM: globs

`FROM` is optional for `SELECT`: without it the query searches every file a backend owns, like grep over a repo. Write statements always need an explicit `FROM`.

- A pattern **without `/`** matches the file name anywhere under the working directory: `'*.test.ts'`.
- A pattern **with `/`** matches the path relative to the working directory: `'packages/*/src/**/*.ts'`. Only its literal prefix (`packages/`) is walked, so a narrow path is much faster than `'*.ts'` on a big repo.
- Several patterns are OR-ed: `FROM '*.ts', '*.tsx'`.
- `.gitignore`, `.ignore` and hidden files are skipped.
- Files whose extension no language backend handles are skipped silently.

## WHERE / ORDER BY expressions

Access: `c.name`, `c.args[0]`, `c.meta.path`, `c.args.length`, `c.text.length`. A missing field is `null`, not an error.

Literals: `'str'`, `42`, `1.5`, `TRUE`, `FALSE`, `NULL`.

| Operator | Meaning |
|---|---|
| `=` `==` `===` | Equal (strict: `1 = '1'` is false) |
| `!=` `!==` | Not equal |
| `<` `>` `<=` `>=` | Numbers or strings (strings compare lexicographically, so ISO dates work) |
| `LIKE` `NOT LIKE` | SQL pattern: `%` any run, `_` one char. Case-sensitive. |
| `IN (a, b, ...)` `NOT IN (...)` | Equal to any / none of the values: `c.kind IN ('call', 'import')` |
| `AND` `&&` | Logical and |
| `OR` `\|\|` | Logical or |
| `NOT` | SQL not: wraps the whole comparison, `NOT a = b` is `NOT (a = b)` |
| `!` | JS not: binds to the operand, `!a = b` is `(!a) = b` |
| `IS NULL` `IS NOT NULL` | Missing value, or an unmatched OUTER JOIN side (`WHERE c IS NULL`) |

`NULL = NULL` is true in SQL-lang (JS-like), unlike standard SQL. Prefer `IS NULL` for clarity.

Precedence, loosest first: `OR` → `AND` → `NOT` → `=` `!=` `LIKE` → `<` `>` `<=` `>=` → `!` and member access. Use parentheses when in doubt.

Comparing values of different types (`'a' < 1`) is false, never an error.

## ORDER BY and LIMIT

- `ORDER BY c.line DESC` sorts by any expression. Default is `ASC`. Ties keep file order.
- Without `ORDER BY`, results are in file-path order, then source order.
- `LIMIT n` without `ORDER BY` stops scanning early, so `LIMIT 1` on a big repo is fast.

## Errors

Errors name the position (character offset) and what was expected:

```
SyntaxError: expected FROM at 11, got Eof
SyntaxError: unexpected character '-' at 30
unknown field 'nme'. Known: *, kind, lang, name, ...
EvalError: unknown identifier 'x'
```

A file that fails to parse does not fail the query: it is reported in `warnings` and skipped.

## Examples

```sql
-- test by name
SELECT call AS c FROM '*.test.ts' WHERE c.name = 'test' AND c.args[0] = 'simple test' LIMIT 1

-- function definition, location only
SELECT function AS f (path, line, column) FROM '*.ts' WHERE f.name = 'normalizePath'

-- all async arrow functions
SELECT arrow AS f (name, path, line) FROM '*.ts' WHERE f.extra.async

-- functions in large files, biggest file first
SELECT function AS f (name, path, line) FROM 'src/**/*.ts' WHERE f.meta.size > 10000 ORDER BY f.meta.size DESC
```

Not supported yet: subqueries outside INSERT anchors, window functions.

## Arithmetic

`+ - * /` on numbers (`f.endLine - f.line`), `+` also joins two strings, unary `-x`. Anything else, and division by zero, is `NULL`. Precedence: `* /` above `+ -` above comparisons.

## GROUP BY and aggregates

```sql
-- most-called names
SELECT call AS c (c.name, count(*) AS n) GROUP BY c.name ORDER BY n DESC LIMIT 10

-- files with many functions, longest function first
SELECT function AS f (path, count(*) AS fns, max(f.endLine - f.line) AS longest)
  FROM 'src/**/*.ts' GROUP BY f.path HAVING fns > 40 ORDER BY longest DESC

-- totals, no GROUP BY: one row
SELECT function AS f (count(*) AS n, avg(f.endLine - f.line) AS avg_len)

-- how often each function in a file is called (JOIN + GROUP BY)
SELECT function AS f (f.name, count(c.name) AS calls) FROM 'src/utils.ts'
  LEFT JOIN call AS c IN 'src/**/*.ts' ON c.name = f.name
  GROUP BY f.name ORDER BY calls DESC
```

| Aggregate | Result |
|---|---|
| `count(*)` | rows in the group |
| `count(expr)` | rows where `expr` is not NULL (with LEFT JOIN: matches only) |
| `min(expr)` / `max(expr)` | smallest / largest value (numbers or strings) |
| `sum(expr)` / `avg(expr)` | over numeric values; `avg` of no values is NULL |

- Aggregates go in the field list; `AS name` names them (default: the function name). `HAVING` and `ORDER BY` can use those names.
- A field that is not an aggregate must be a `GROUP BY` expression (`c.name` / `name`), as in SQL.
- Groups come out in first-seen order unless `ORDER BY` is given; `LIMIT` applies to groups.
- Output rows are objects with the selected fields: `{"name": "expect", "n": 3289}`.

## EXPLAIN and EXPLAIN ANALYZE

`EXPLAIN <SELECT>` shows what the engine will do; `EXPLAIN ANALYZE <SELECT>` also runs the query and reports what happened. Use it when a query is slow or returns nothing.

```
$ sqlang "EXPLAIN ANALYZE SELECT function AS f (path, line) FROM 'crates/**/*.rs' WHERE f.name = 'explain' LIMIT 1"
SELECT function AS f
  entity:    function → categories [function] in every language
  from:      'crates/**/*.rs' (path from cwd) · .gitignore and hidden files skipped
  walk:      crates/ (parallel)
  prefilter: name in ['explain']: files without any of these are not parsed (js, py, rust, go, csharp)
  where:     f.name = 'explain'
  limit:     1; scanning stops once 1 rows are found
  fields:    (path, line)
  cache:     off
  index:     off
  symbols:   off
actual:
  files:     83 walked → 74 matched FROM → 74 with a backend → 0 skipped by index (not read), 65 skipped by prefilter, 9 parsed, 0 from cache, 0 unreadable / unparsable
  rows:      2475 extracted → 190 match the entity → 2 pass WHERE → 1 returned
  time:      walk 7.4 ms · scan 39.4 ms (parallel) · sort 0.0 ms · total 47.8 ms
```

This is a snapshot from this repository; file counts and timings change as the repository changes. `EXPLAIN` prints the plan without reading files. `EXPLAIN ANALYZE` executes the SELECT and adds `actual`, including index skips, parse/cache counts, join-step notes, and timings.

| Line | Tells you |
|---|---|
| `entity` | Categories or the one kind the entity resolved to; for a kind, which languages have it |
| `from` | How each glob matches (file name anywhere vs path from cwd) |
| `walk` | Which directories are listed: only the literal prefix of each glob (`src/**/*.ts` → `src/`), so narrow globs are cheap |
| `prefilter` | Whether files are skipped before parsing, or how to enable it |
| `where` | The filter as parsed (precedence made explicit); whether it reads `text` |
| `join` / `pushdown` | Hash join or nested loop, and which WHERE parts run while scanning each side |
| `limit` | Whether scanning stops early or the limit applies after sorting / joining |
| `actual: files` | Where files were lost: walked → glob → backend → prefilter → parsed / cached / unparsable |
| `actual: rows` | Where rows were lost: extracted → entity → WHERE → returned |
| `actual: time` | Directory walk vs parallel scan vs sort; per join step: strategy, sizes, time |
| `index` | Whether the name index is enabled and usable for this filter |

`EXPLAIN` works for SELECT only. To see what a write statement would do, run it without `--write`: the diff is the plan.

## JOIN

Correlate two kinds of rows, e.g. tests with the functions they test, or calls with definitions.

```sql
-- tests named after a function, with that function's location
SELECT call AS t (t.args, f.path, f.line) FROM '*.test.ts'
  INNER JOIN function AS f IN 'src/**/*.ts' ON t.args[0] = f.name
  WHERE t.name = 'test'

-- dead code: functions nobody calls
SELECT function AS f (name, path, line) FROM 'src/**/*.ts'
  LEFT JOIN call AS c ON c.name = f.name
  WHERE c IS NULL
```

| Join | Rows |
|---|---|
| `JOIN`, `INNER JOIN` | Pairs where `ON` is true |
| `LEFT [OUTER] JOIN` | Every left row; right side `NULL` when nothing matches |
| `RIGHT [OUTER] JOIN` | Every right row; left side `NULL` when nothing matches |
| `FULL [OUTER] JOIN` | Both, with `NULL` on the missing side |

- `IN '<glob>'` picks the joined files. Without it the main `FROM` globs are used.
- Several joins chain left to right. Every `AS` name must be unique.
- **Output:** each row is an object keyed by alias, `{"t": {...}, "f": {...}}`, with `null` for an unmatched side. In the field list, `f.path` selects from `f`, a bare `f` selects all of `f`'s default fields, and unprefixed fields belong to the main alias. A side with no selected fields is left out of the row.
- **Speed:** `ON a.x = b.y` (an equality between the two sides, optionally `AND` other conditions) uses a hash join. Any other `ON` (`LIKE`, `<`) compares every pair, which is fine for thousands of rows and slow for millions.
- WHERE conditions that use only one side are applied while scanning that side, when the join cannot null it out. Results are the same either way; only the speed differs.

Additional metadata examples:

```sql
-- generic interfaces whose first type parameter is constrained
SELECT interface AS i (name, generics, path, line) FROM '*.ts' WHERE i.generics[0] LIKE '% extends %';

-- classes extending a base class
SELECT class AS c (name, path, line) FROM '*.ts' WHERE c.extra.extends LIKE 'Base%';
```
