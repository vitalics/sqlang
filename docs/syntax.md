# Query syntax

```
SELECT <entity> [AS alias] [(field, ...)]
FROM '<glob>' [, '<glob>' ...]
[WHERE <expr>]
[ORDER BY <expr> [ASC | DESC]]
[LIMIT <n>]
```

Keywords are case-insensitive. A trailing `;` is allowed. `-- comment` runs to end of line. Strings use `'`, `"` or `` ` `` with `\` escapes.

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
| `LIKE` | SQL pattern: `%` any run, `_` one char. Case-sensitive. |
| `AND` `&&` | Logical and |
| `OR` `\|\|` | Logical or |
| `NOT` | SQL not: wraps the whole comparison, `NOT a = b` is `NOT (a = b)` |
| `!` | JS not: binds to the operand, `!a = b` is `(!a) = b` |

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

Not supported yet: arithmetic (`+`, `-`), `IN (...)`, `GROUP BY` / `COUNT`, joins.

-- generic interfaces whose first type parameter is constrained
SELECT interface AS i (name, generics, path, line) FROM '*.ts' WHERE i.generics[0] LIKE '% extends %'

-- classes extending a base class
SELECT class AS c (name, path, line) FROM '*.ts' WHERE c.extra.extends LIKE 'Base%'
