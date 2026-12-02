# Row fields

Every match is one row. All languages produce the same fields.

| Field | Type | Description |
|---|---|---|
| `kind` | string | Language-specific kind: `call`, `method`, `class`, `interface`, ... ([kinds.md](kinds.md)) |
| `category` | string | Portable category: `call`, `function`, `type`, `variable`, `module` |
| `lang` | string | Backend id, e.g. `js` |
| `name` | string | Call: callee text (`expect(a).toBe`). Function / class / variable: its name, `<anonymous>` if none |
| `args` | list | Call: argument values. Function: parameter source (`a: number`) |
| `generics` | list | Type parameters on definitions (`["T", "K extends keyof T"]`), type arguments on calls. Omitted when empty |
| `text` | string | Full source of the node |
| `path` | string | File path relative to the working directory |
| `file` | string | Absolute file path (not returned by default) |
| `line`, `column` | number | Start position, 1-based, column in characters |
| `endLine`, `endColumn` | number | Position just after the last character (exclusive end) |
| `meta` | object | File metadata, see below (not returned by default) |
| `extra` | object | Language-specific fields, see below |

`path:line:column` can be opened directly by editors and by Claude Code.

## Call arguments

| Source | Value in `args` |
|---|---|
| `'str'`, `"str"`, `` `str` `` (no `${}`) | `"str"` |
| `42`, `true`, `null` | `42`, `true`, `null` |
| `() => {...}`, `function () {...}` | `"<fn>"` |
| `class {...}` | `"<class>"` |
| anything else | its source text: `"{ a: 1 }"`, `"path.join(a, b)"` |

Callbacks are collapsed to `<fn>` because their bodies can be large (`test('x', () => {...})`). The full code is still in `text`, and the callback itself is a separate `function` row. To find calls with a callback argument: `WHERE c.args[1] = '<fn>'`.

## File metadata: `meta`

| Field | Example | Notes |
|---|---|---|
| `meta.path` | `src/a.ts` | Same as `path` |
| `meta.size` | `229` | Bytes |
| `meta.created` | `2026-12-01T09:07:02Z` | ISO-8601 UTC. `null` where the filesystem has no birth time (some Linux setups) |
| `meta.modified` | `2026-12-01T09:14:07Z` | ISO-8601 UTC |
| `meta.mode` | `644` | Octal permission bits. Unix only, `null` on Windows |
| `meta.rights` | `rw-r--r--` | Unix only, `null` on Windows |

Dates compare as strings: `WHERE f.meta.modified > '2026-11-01'`.

## Language-specific: `extra`

JS / TS backend:

| Field | On kinds | Meaning |
|---|---|---|
| `extra.async` | `function`, `method`, `arrow` | `async` |
| `extra.generator` | `function`, `method` | `function*` |
| `extra.extends` | `class` | Base class with type arguments: `"Base<T>"` |
| `extra.extends` | `interface` | List: `["Base", "Disposable"]` |
| `extra.implements` | `class` | List: `["Repo<T>", "Iterable<T>"]` |
| `extra.abstract` | `class` | `abstract class` |
| `extra.const` | `enum` | `const enum` |
| `extra.source` | `import`, `export` | Module specifier: `'./api'` (`export` only with `from`) |
| `extra.local` | `import` | Local binding name (`gu` in `import { getUser as gu }`) |
| `extra.default` / `extra.namespace` | `import` | `import X from` / `import * as X from` |
| `extra.exported` | `export` | Exported name (`b` in `export { a as b }`) |

Empty `extra` is omitted from output.

Python rows use the shared fields. Dockerfile rows add `extra.directive`
(`FROM`, `RUN`, `ARG`, and so on). Their `args[0]` is the instruction payload.

## Field selection

Pick which fields come back with a list after the alias:

```sql
SELECT call AS c (name, path, line, meta.modified) FROM '*.ts'
```

| List | Returned |
|---|---|
| none | Everything except `meta` and `file` |
| `(name, line)` | Only those fields |
| `(meta)` | The whole `meta` object |
| `(meta.path, meta.size)` | `{"meta": {"path": ..., "size": ...}}` |
| `(*)` | Every field, including `meta` and `file` |

- The alias prefix is optional: `(c.name)` = `(name)`.
- `WHERE` and `ORDER BY` can use any field, selected or not.
- An unknown top-level field is a parse error. An unknown key under `meta` / `extra` is `null`.
- Index segments select one element: `(args[0])` returns `args.0` in compact output and `{"args": {"0": ...}}` in JSON.

The CLI text output (without `--json`) always prints the location header and `text`; selection applies to `--json` and MCP.
