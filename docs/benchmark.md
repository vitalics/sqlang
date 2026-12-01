# Benchmark: context tokens for code navigation

How many tokens does an agent put into its context to answer typical navigation questions, with and without SQL-lang?

## Setup

- **Codebase:** [vitejs/vite](https://github.com/vitejs/vite) at `14c7399`, 615 `.ts` files.
- **Tokenizer:** `tiktoken` `cl100k_base`. This is not Claude's tokenizer, so absolute counts differ slightly; the ratios are what matter.
- **Counted:** tool input + tool output for every call the task needs.

Three strategies per task:

| Strategy | What the agent does |
|---|---|
| **Typical** | `grep -rn` to locate, then `Read` the whole file (Claude Code's `Read`: `cat -n`, up to 2000 lines) |
| **Economical** | `grep -rn`, then `Read` a 60-line window around the hit. A best case: the agent has to guess the window right |
| **SQL-lang** | One MCP `query` call with a field list |

## Results

| Task | Typical | Economical | SQL-lang | SQL-lang query |
|---|---:|---:|---:|---|
| 1. Show a test by name | 1 907 (2 calls) | 299 (2) | **229** (1) | `(path, line, text) ... WHERE c.name = 'test' AND c.args[0] = '...' LIMIT 1` |
| 2. Show a function definition | 22 970 (2) | 653 (2) | **149** (1) | `(path, line, text) ... WHERE f.name = 'normalizePath' LIMIT 1` |
| 3. Find all call sites | 4 214 (1) | 4 214 (1) | **3 767** (1) | `(path, line, column) ... WHERE c.name = 'normalizePath'` |
| 4. List tests in a file | 1 871 (1) | **153** (1) | 293 (1) | `(name, args, line) ... WHERE c.name = 'test' ... AND c.path LIKE '%static.spec.ts'` |
| **Total** | 30 962 | 5 319 | **4 438** | |

One-time cost: the MCP tool description is ~410 tokens per session.

## Reading the numbers

- **Biggest win: pulling one block out of a big file.** On task 2, SQL-lang uses 150× fewer tokens than the typical strategy and 4× fewer than the economical one. `utils.ts` is ~2000 lines, and SQL-lang returns exactly the function.
- **One call instead of two.** Locate-then-read becomes a single query, and there is no window size to guess.
- **More precise matches.** On task 3, grep returns 167 lines, including imports and comments. SQL-lang returns 171 actual calls and no false positives. grep also misses multi-line calls.
- **Where grep still wins.** For a flat list of matching lines (task 4), `grep -n` output is about as small as it gets. SQL-lang's JSON keys add overhead.

## History

| Change | Task 3 | Task 4 |
|---|---:|---:|
| First version: every row carried `meta`, absolute paths | 18 247 | 2 942 |
| Field selection, `meta` opt-in, relative `path` | 3 801 | 2 038 |
| Callback arguments collapsed to `<fn>` | 3 767 | **293** |

## Caveats

- The economical strategy assumes the agent picks a good window on the first try. Real agents often read whole files or make another call.
- Four tasks on one repository. Ratios will vary with file sizes and naming.
- Warnings (unparseable fixture files in vite) are included in SQL-lang's output and cost ~90 tokens.

## Reproduce

```bash
pip install tiktoken
./bench/run.sh   # clones vite into target/bench/vite at the pinned commit, builds, measures
```
