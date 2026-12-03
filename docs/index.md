# Name index

`sqlang index` writes `.sqlangindex`: for every source file a fingerprint (size, mtime, backend version) and the `name` / `extra.method` values of its rows, stored as *name → files*. With `--index`, a query that filters on a name skips every unchanged file that does not contain the name **without reading it**: one `stat` instead of a read and a substring scan.

```bash
sqlang index                                   # build (all backends, .gitignore respected)
sqlang --index "SELECT method AS m (path, line) FROM '*.cs' WHERE m.name = 'GetAccount'"
sqlang --index-location .cache/names "..."     # custom path (parent dirs created; implies --index)
sqlang mcp --index                             # MCP: reloaded when the file changes
```

Add `.sqlangindex` to `.gitignore`.

## When it is used

| WHERE (top-level `AND` part) | Index |
|---|---|
| `x.name = 'n'` | used |
| `x.name IN ('a', 'b')`, `x.name = 'a' OR x.name = 'b'` | used |
| `x.extra.method = 'n'`, also OR-ed with `x.name = 'n'` | used |
| `x.name LIKE 'n%'`, `x.text LIKE ...`, no name filter | not used: every file is scanned |

`EXPLAIN` says whether the index applies, and `EXPLAIN ANALYZE` counts `skipped by index (not read)`.

## Freshness

Results never depend on the index being up to date:

- A file whose size, mtime or backend version changed since `sqlang index` is scanned as usual.
- A file the index does not know (new, or unparsable when the index was built) is scanned as usual.
- A deleted file is not walked, so its index entry is ignored.

The index also **keeps itself fresh**: every file a query had to parse because its entry was missing or stale is written back after the query (CLI and MCP). The next query skips it again. Entries of deleted files are dropped on that write. `--stats` prints `index: N file(s) refreshed`. Files cut by the text prefilter are not parsed, so they are refreshed by a later query that does parse them, or by `sqlang index`.

## Measured

Warm file-system cache, median of 5, results identical with and without the index (md5):

| Repo | Query | No index | `--index` |
|---|---|---:|---:|
| C#, 4 448 files | `m.name = 'GetAccount'` | 230 ms | **83 ms** |
| C#, 4 448 files | `c.extra.method = 'GetAccount'` | 206 ms | **96 ms** |
| vite, 609 `.ts` files | `f.name = 'normalizePath'` | 61 ms | 62 ms |

On the C# repo, 4 430 of 4 448 files are skipped unread. Building takes ~1 s; the index is 7.1 MB.

**Use it on large repos and with slow-parsing backends** (tree-sitter: C#, Go, Python, Rust). On small JS/TS repos oxc parses so fast that loading the index costs about what it saves.

## Index vs cache

| | `--index` | `--cache` |
|---|---|---|
| Stores | names per file | every extracted row |
| Helps | name queries: skips reading files | full scans with slow backends: skips parsing |
| Size (C#, 4.4k files) | 7.1 MB | 27 MB |

They combine: files the index cannot skip are served from the cache.
