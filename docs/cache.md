# Cache

`--cache` works like `eslint --cache`: rows extracted from each file are stored in `.sqlangcache`, and unchanged files skip parsing on the next run.

```bash
sqlang --cache "SELECT ..."                          # .sqlangcache in cwd
sqlang --cache-location .cache/sqlang.json "..."     # custom path (parent dirs created)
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

The cache stores byte offsets, not source text. `text` is sliced from the current file on a hit, so the cache cannot show stale code for a file it considers unchanged.

## Is it faster? Measured, not assumed

vite, 609 `.ts` files, release build, one query:

| Mode | Time |
|---|---:|
| CLI, no cache | **83 ms** |
| CLI, `--cache`, warm | 118 ms |
| MCP, no cache, 2nd+ call | ~58 ms |
| MCP, `--cache`, 2nd+ call (in memory) | ~53 ms |

**With the JS / TS backend the cache does not pay off.** oxc parses faster than the 7.6 MB JSON cache loads, and every file is still read to slice `text`. So the cache is off by default.

It is there for backends where extraction is expensive (tree-sitter grammars, LSP / SCIP enrichment), and as the storage layer for a future **name index**: `WHERE c.name = 'x'` could look up candidate files and skip reading the rest. That is where the large-repo win is expected.

## Backend authors

- Fill `CodeNode::start` / `end` with the byte range of `text`. The cache restores `text` from them.
- Bump `Language::version()` whenever the rows for the same source change. Otherwise users get stale rows until they delete the cache.
