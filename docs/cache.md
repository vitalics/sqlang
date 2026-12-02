# Cache

`--cache` works like `eslint --cache`: rows extracted from each file are stored in `.sqlangcache`, and unchanged files skip parsing on the next run.

```bash
sqlang --cache "SELECT ..."                          # .sqlangcache in cwd
sqlang --cache-location .cache/sqlang.bin "..."      # custom path (parent dirs created)
sqlang --cache-strategy content "..."                # hash instead of mtime
sqlang --cache --stats "..."                         # print hits / misses to stderr
sqlang mcp --cache                                   # warm in memory between tool calls, persisted to disk
```

Add `.sqlangcache` to `.gitignore`.

## When a file is re-parsed

| Strategy | Unchanged when | Use for |
|---|---|---|
| `metadata` (default) | same size and mtime | Local work. Fast decision, no hashing |
| `content` | same size and content hash | CI, after `git checkout`, `touch`, copying files |

Any of these drops the whole cache or an entry:

- A different cache format version or strategy drops the whole file.
- A backend `version()` change (`js@0.1.0+1`) re-parses that backend's files.
- A corrupt or unreadable cache file is ignored and rewritten. It never fails a query.
- Deleted files are pruned on save.
- Files that fail to parse are not cached and are retried every run.

The cache stores byte offsets, not source text. Metadata hits avoid reading the
source until a matching row needs `text`; content-hash hits still read it to
verify the hash. The file format is binary and versioned. Older JSON caches
are ignored and rebuilt automatically.

## Is it faster? Measured, not assumed

vite, 609 `.ts` files, release build, one query:

| Mode | Time |
|---|---:|
| CLI, no cache | 46.3 ms |
| CLI, `--cache`, warm | **44.5 ms** |

The query was `SELECT function ... WHERE f.name = 'normalizePath'` over 609
Vite `.ts` files, a release build, seven warmed repetitions (median). Before
this change the warm CLI run took about 115 ms and the cache was 9.5 MB. The
binary cache is 3.6 MB. The small speed difference above is machine dependent,
so the cache remains off by default.

A broad `SELECT function` returning 8 120 rows was still slower with the
cache (about 110 ms versus 94 ms without it), because those rows must be
reconstructed and their source text loaded. The cache is most useful for
selective queries and for backends with expensive parsing.

C# (tree-sitter), 4 448 files, warm file-system cache, median of 5:

| Query | No cache | `--cache`, warm |
|---|---:|---:|
| Full scan: `WHERE m.text LIKE '%Account%'` | 1 182 ms | **520 ms** |
| Name query: `WHERE m.name = 'GetAccount'` (prefilter skips most files) | **235 ms** | 274 ms |

Rule of thumb: use `--cache` with slow-parsing backends (tree-sitter: C#, Go, Python, Rust) for queries that scan everything (`text LIKE`, `extra.*`, no name filter). Skip it for name queries: the prefilter already avoids parsing, and loading the cache (27 MB here) costs more.

The cache also supports backends where extraction is expensive. Exact `name`
filters already avoid reconstructing unrelated cached rows. A future per-file
name index could avoid loading the full archive for selective queries.

## Backend authors

- Fill `CodeNode::start` / `end` with the byte range of `text`. The cache restores `text` from them.
- Bump `Language::version()` whenever the rows for the same source change. Otherwise users get stale rows until they delete the cache.
