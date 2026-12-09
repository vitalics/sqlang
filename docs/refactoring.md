# Refactoring: UPDATE, DELETE, INSERT, UPSERT

Write statements change source files. **Every one is a dry run by default**: you get a unified diff and nothing is written. Add `--write` (CLI) or `apply: true` (MCP `mutate` tool) to apply.

```bash
sqlang "UPDATE call AS c FROM 'src/**/*.ts' SET c.name = 'fetchUser' WHERE c.name = 'getUser'"
# --- a/src/api.ts
# +++ b/src/api.ts
# -const user = getUser(id);
# +const user = fetchUser(id);
# dry run: 3 edit(s) in 2 file(s); re-run with --write to apply

sqlang --write "UPDATE ..."     # apply
sqlang --json "UPDATE ..."      # {"applied", "files", "edits", "diff", "warnings"}
```

## Statements

### UPDATE

```sql
UPDATE <entity> [AS a] FROM '<glob>' SET a.<field> = <expr> [, ...] [WHERE <expr>] [LIMIT n]
```

| Field | Replaces | Example |
|---|---|---|
| `name` | The node's name: function / class / method / variable name, or the callee for calls | `SET c.name = 'fetchUser'` |
| `text` | The whole statement (`stmt_span`) | `SET f.text = 'export function f() { return 1 }'` |
| `args[N]` | One call argument or function parameter, by index | `SET c.args[1] = '{ method: "POST" }'` |
| `local` | The alias of an import (`extra.local`) | `SET i.local = 'api'` turns `import { get as g }` into `import { get as api }` |

- Renaming a call replaces only the **last segment** of the callee, so receivers are kept: `this.repo.getUser(1)` becomes `this.repo.fetchUser(1)`. `name` still holds the whole callee (`this.repo.getUser`), and `extra.method` the last segment, so match method calls with `WHERE c.extra.method = 'getUser'`.
- An arrow function's name is its variable: `UPDATE arrow ... SET f.name = 'double'` renames `const twice = ...`.
- Anonymous nodes and string-named modules have no name to set. That is an error, not a skip.
- `args[N]` is located in the node's source: the first `(` after the name, split at top-level commas (nesting and string literals respected). If that count differs from the row's `args` (a Kotlin trailing lambda, macro syntax), the edit is refused: use `SET text`.
- Import and export specifiers are renameable: `import { getUser as gu }` renames the imported name and keeps the local alias `gu`. Rename the alias itself with `SET i.local`. An import without an alias is an error for `SET local`.
- On an `import` row, SELECT `text` remains the specifier text so `text == source[start..end]`. `SET text` instead replaces the whole declaration when it has exactly one specifier. For multiple specifiers it is refused: `import has N specifiers; use SET x.name or edit the declaration`.
- If replacement text starts with a documentation comment, contiguous old documentation comments directly above the statement are replaced too. Without a new documentation comment, the old one is kept. Supported by JS/TS (`/** */`, `///`), Rust (`/** */`, `/*! */`, `///`, `//!`), Python (`#`), and Go (`//`). A blank line detaches the old comment.
- Zero matching rows are an error (`0 rows matched`, exit code 1). If rows matched but their replacement is identical, the command succeeds and reports `matched N rows, result identical`.

### DELETE

```sql
DELETE <entity> [AS a] FROM '<glob>' [WHERE <expr>] [LIMIT n]
```

Removes the whole statement that holds the node, so no half-statements are left behind:

| Node | Removed |
|---|---|
| `function f` in `export function f() {}` | `export function f() {}` |
| arrow `f` in `const f = () => {};` | `const f = () => {};` |
| call in `foo();` | `foo();` |
| method `m` | the whole member, `static async m() {}` |

If the statement is alone on its line(s), the line goes too, plus one blank line when two blank lines would otherwise remain.

Refused, with an error naming the location:

- **A node that is not a statement on its own:** a call inside an expression (`return fetch(x)`), a callback argument, or one of several declarators (`let a = 1, b = 2`).
- **Nested matches:** when both an outer and an inner function match, only the outer delete is kept. Deleting it removes the inner one anyway.

### INSERT

```sql
INSERT INTO '<file>' [AT START | AT END | BEFORE (<anchor>) | AFTER (<anchor>)] VALUES ('<code>' [, '<code>' ...])
<anchor> = SELECT <entity> [AS x] [FROM '<glob>'] [WHERE <expr>]
```

- The default position is `AT END`. `AT START` and `AT END` create the file (and its directories) if it is missing.
- The anchor must match **exactly one** node in `<file>`. Zero or several matches is an error that lists the candidates.
- `BEFORE` / `AFTER` put the code on its own lines, indented like the anchor. Definitions (functions, types, modules) get a blank line between them; statements do not.
- Several values are inserted in order, one per line.
- Write multi-line code with `\n` (also `\t`, `\'`, `\\`):

```sql
INSERT INTO 'src/math.ts' AFTER (SELECT function AS f WHERE f.name = 'add')
  VALUES ('export function sub(a: number, b: number) {\n  return a - b;\n}')
```

### UPSERT

```sql
UPSERT <entity> INTO '<file>' VALUES ('<code>' [, ...])
```

For each value: parse it, take its first named node of `<entity>`, and look in `<file>` for a node with the **same kind and name**.

| Found | Result |
|---|---|
| none | append the value at the end (file created if missing) |
| one | replace that node's whole statement with the value |
| several | error |

The value replaces the whole statement, including `export`, so write the code exactly as it should end up. A value beginning with a documentation comment also replaces the attached old documentation comment; otherwise the old comment is kept. Running the same UPSERT twice changes nothing the second time.

```sql
UPSERT function INTO 'src/utils.ts' VALUES ('export function slug(s: string) {\n  return s.toLowerCase();\n}')
UPSERT type INTO 'src/types.ts' VALUES ('export interface User { id: string }')
```

## RENAME: by meaning, not by name (SCIP)

`UPDATE ... SET name` matches by **name**. It can rename an unrelated symbol that happens to share the name, and it misses uses that are not rows (a function passed as a value, a type in a signature). `RENAME` uses a semantic index instead and rewrites exactly the occurrences of **one symbol**.

```bash
rust-analyzer scip .                       # or another indexer, see below -> index.scip
sqlang --scip index.scip "RENAME function AS f FROM 'src/util.rs' WHERE f.name = 'get_user' TO 'fetch_user'"
sqlang --scip index.scip --write "RENAME ..."                  # apply
sqlang --scip index.scip "RENAME SYMBOL 'rust-analyzer cargo demo 0.1.0 util/get_user().' TO 'fetch_user'"
```

Measured on a small Rust project where `util::get_user` and the method `Repo::get_user` share a name:

| | `UPDATE ... SET name` | `RENAME` |
|---|---|---|
| `Repo::get_user` and `r.get_user()` (other symbol) | renamed (wrong) | untouched |
| `let f = get_user;` (used as a value) | missed (build breaks) | renamed |
| definition, `pub use`, call inside `assert_eq!` | renamed | renamed |

How it works and when it refuses:

- The query selects rows. Their `extra.symbol` values must be **exactly one** symbol, otherwise the error lists the candidates so you can narrow the `WHERE`.
- Every occurrence of that symbol in every indexed file is rewritten. File-local symbols (`local N`) stay in their file.
- **Stale index:** the text at every occurrence must equal the old name, and positions must fit the file. Otherwise nothing is written and the error says *the index is out of date*: re-run the indexer.
- The usual checks still apply: write boundaries, re-parse, no overlaps, stale-file check on `--write`.

With `--scip`, every query row whose name matches an occurrence also gets `extra.symbol` (the SCIP symbol string) and `extra.definition` (`true` for the definition), so you can search by meaning: `WHERE c.extra.symbol = '...'`.

| Language | Indexer | Command | Checked |
|---|---|---|---|
| Rust | rust-analyzer | `rust-analyzer scip .` | yes |
| TS / JS | scip-typescript | `npx @sourcegraph/scip-typescript index` | yes |
| Python | scip-python | `scip-python index . --project-name <name> --project-version <v>` (needs a git repo) | yes |
| Go | scip-go | `go run github.com/scip-code/scip-go/cmd/scip-go@latest` | yes |
| C# | scip-dotnet | `dotnet tool install scip-dotnet --tool-path <dir>`, then `<dir>/scip-dotnet index` | yes |
| Java / Kotlin | scip-java | `scip-java index` | no |

"Checked" means: on a sample with a function, a same-name method on another type and the function used as a value, `RENAME` changed the function, its import and the value use, and left the method alone. A name-based `UPDATE` renamed the method too. Indexers that write the newer `single_line_range` / `multi_line_range` fields (scip-go) are read the same as the old `range` array.

If one `RENAME` selects rows that belong to more than one symbol (say, two same-name methods in one file), nothing is written: narrow `WHERE`, e.g. by `kind` or `line`.

## Safety

Each step runs before anything is written:

1. **Overlap check.** Two edits touching the same bytes fail the plan, e.g. `SET text` on nested calls `f(f(1))`.
2. **Re-parse check.** Every changed file is parsed again. A change that turns a clean file into one with syntax errors fails the **whole** plan. If the file already had errors, the change goes ahead with a warning.
3. **Stale check.** `--write` compares each file with the content the plan was built from. If it changed in the meantime (an editor, another agent), nothing is written.
4. **Atomic writes.** Each file is written to a temp file, then renamed.

5. **Write boundaries.** File paths in INSERT / UPSERT must be relative and free of `..`. Every written path must resolve (symlinks included) inside the working directory, outside `.git/`, and to a file a language backend owns.

Not checked by UPDATE: types and name resolution (use RENAME with an index for that). A rename by UPDATE matches by name, so it can touch an unrelated symbol with the same name, and `x.extra.method = 'getUser'` matches every method with that name on any receiver. Review the diff, then run your type checker and tests.

## Refactoring recipes

```sql
-- Rename a function, its calls, imports and re-exports in one statement
UPDATE * AS x FROM 'src/**/*.ts' SET x.name = 'fetchUser'
  WHERE (x.name = 'getUser' OR x.extra.method = 'getUser')
    AND x.kind IN ('function', 'method', 'call', 'import', 'export')

-- Find dead code first (read-only), then delete it
SELECT function AS f (name, path, line) FROM 'src/**/*.ts'
  LEFT JOIN call AS c ON c.name = f.name WHERE c IS NULL
DELETE function AS f FROM 'src/**/*.ts' WHERE f.name = 'unused'

-- Remove leftover debug calls
DELETE call AS c FROM 'src/**/*.ts' WHERE c.name = 'console.log'

-- Move a function: copy it to the new file, then delete the original
UPSERT function INTO 'src/new.ts' VALUES ('export function moved() {}')
DELETE function AS f FROM 'src/old.ts' WHERE f.name = 'moved'
```

## MCP

The `mutate` tool takes `sql`, optional `cwd`, and `apply` (default `false`). It is annotated `destructiveHint: true`, so clients can ask for confirmation. The read-only `query` tool rejects write statements. See [mcp.md](mcp.md).
