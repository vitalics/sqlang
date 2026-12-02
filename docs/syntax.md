# Query syntax

```
SELECT <entity> [AS alias] [(field, ...)]
FROM '<glob>' [, '<glob>' ...]
[[INNER | LEFT [OUTER] | RIGHT [OUTER] | FULL [OUTER]] JOIN <entity> [AS b] [IN '<glob>', ...] ON <expr>] ...
[WHERE <expr>]
[ORDER BY <expr> [ASC | DESC]]
[LIMIT <n>]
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

- A pattern **without `/`** matches the file name anywhere under the working directory: `'*.test.ts'`.
- A pattern **with `/`** matches the path relative to the working directory: `'packages/*/src/**/*.ts'`.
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

Not supported yet: arithmetic (`+`, `-`), `GROUP BY` / `COUNT`, subqueries outside INSERT anchors.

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

-- generic interfaces whose first type parameter is constrained
SELECT interface AS i (name, generics, path, line) FROM '*.ts' WHERE i.generics[0] LIKE '% extends %'

-- classes extending a base class
SELECT class AS c (name, path, line) FROM '*.ts' WHERE c.extra.extends LIKE 'Base%'
