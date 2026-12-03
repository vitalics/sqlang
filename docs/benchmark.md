# Benchmark: context tokens for code navigation

How many tokens does an agent put into its context to answer typical navigation questions, with and without SQL-lang?

## Summary

Agents today locate code with grep and read only a window around the hit. That is the baseline that matters. Numbers below use the compact MCP format (default).

| Task | vs grep + Read 50-line windows | vs ideal grep + Read of exactly the block | Tool calls |
|---|---|---|---|
| Show a test | **2.1–7.2×** fewer tokens | 1.5–5.8× fewer | 1 instead of 2–2.4 |
| Show a function | **2.8–6.3×** fewer | 2.2–5.0× fewer | 1 instead of 2 |
| Where is X called | — (grep output is the answer) | 0.65–1.95× (SQL-lang wins on 3 of 4 repos) | 1 vs 1 |
| List tests in a file | — | 0.71–1.76× (grep wins on 2 of 3 repos) | 1 vs 1 |

**Total, all tasks against the ideal grep agent: 1.4–2.9× fewer tokens. Including the ~530 tokens of tool descriptions paid once per session: 1.2–2.5×.** Measured on 4 repos (19–5 105 JS/TS files) with random targets, see below.

- **SQL-lang saves the most when the answer is a block of code.** A grep agent pays for the grep output, then for one or more guessed windows. `grep -C` is worse still: it prints context around *every* hit of a common name.
- **For lists of lines it is close to grep.** Use it there for precision (comments, strings and imports are not matched, multi-line calls are found) and for questions grep cannot express (JOIN, refactoring).
- **Reading whole files** (older agents) costs 9.5–24× more. That is an upper bound, not today's typical case. The often-quoted "~7×" is the hand-picked vite run against that baseline.

What changed the numbers: compact output (tables grouped by file, blocks for code, short skipped-file notes) cut SQL-lang's totals by 18–27% compared with JSON; tool descriptions went from 938 to 529 tokens.

## Real agent (`bench/llm_bench.py`, probe)

The benchmarks above *simulate* grep strategies. This one runs Claude Code itself (`claude -p`, Sonnet 5) on the same questions with two toolsets: **grep** = Grep / Glob / Read, **sqlang** = only the SQL-lang `query` tool. User settings, hooks and other MCP servers are off; answers are checked against known ground truth. vite, 3 tasks, MCP tool search disabled in both modes (`ENABLE_TOOL_SEARCH=false`) so both start with their tools loaded.

| Task | grep: turns / input tokens / cost | sqlang: turns / input tokens / cost |
|---|---|---|
| Where is `normalizePath` defined | 2 / 65.3k / $0.271¹ | 2 / 62.9k / $0.015–0.261¹ |
| Show the test `'treats query syntax …'` | 2 / 65.9k / $0.034 | 2–3 / 63.3–95.2k / $0.021–0.041 |
| Every call site of `isFileServingAllowed` | 2 / 65.8k / $0.034 | 4–5 / 128–162k / $0.052–0.064 |

All answers correct in both modes. ¹ First run of a session pays prompt-cache creation; the spread is that, not the tool.

What this shows:

- **In a real agent loop, turns dominate cost, not tool output.** Each turn re-sends ~31k tokens of system prompt and tools; SQL-lang's saving per answer is hundreds of tokens. One extra turn costs more than every saving in the simulated benchmarks combined.
- **SQL-lang is on par when the first query is the answer** (definition, test body): same 2 turns, slightly fewer input tokens.
- **It loses when the agent double-checks.** On "every call site" the first query was already correct, yet Sonnet re-checked with `LIKE` and a text search, 2–3 extra turns, about +65% cost. grep answers in one call the model trusts.
- **Fixed during the probe**, measured on the same tasks: MCP tool search added a `ToolSearch` turn to every sqlang run (harness setting, now disabled for the comparison); `FROM` became optional so the first query covers the whole repo instead of `'*.ts'` only; the tool description points to `extra.method` for method calls; result headers say how many files were searched. A preview line of code per row did **not** reduce re-checking and was removed.

### CLI instead of MCP

Same tasks, Claude Code's **default** settings (deferred MCP tool loading on), alternating runs. Mode `cli` = Bash restricted to the `sqlang` binary, with the tool description given as plain instructions (as a CLAUDE.md section would be): no MCP schema, no `ToolSearch` turn.

| Task | grep | sqlang MCP | sqlang CLI |
|---|---|---|---|
| Where is `normalizePath` defined | 2 turns / 37k | 3 / 52k | **2 / 36k** |
| Show the test by name | 2 / 38k | 3 / 52k | 2–3 / 37–55k |
| Every call site | 2 / 37k | 5 / 90k | 3–4 / 55–75k |

- **CLI removes the MCP overhead:** no `ToolSearch` turn and no schema in the prompt. "Show X" tasks now cost the same as grep.
- **Re-checking remains** on "every call site": +1–2 turns over grep. The transport was not the cause; trust in an unfamiliar tool is.
- **Caveat: `cli` is not "sqlang only".** Claude Code auto-approves read-only shell commands, so with Bash available the agent can and does run `grep` even when only `sqlang` is allowed. The extra turns on "every call site" are exactly that: a `grep` re-check of a correct sqlang answer. This is also what happens in real use.

After adding `sqlang agents-md` (the instructions block) and a coverage note in the result header (`· complete: direct calls and member calls (a.b.name), every file and language`), 4 runs each:

| Task | cli turns (4 runs) | grep turns |
|---|---|---|
| Where is `normalizePath` defined | 2, 2, 2, 2 | 2 |
| Show the test by name | 2, 2, 2, 2 | 2 |
| Every call site | 2, 4, 4, 5 | 2 |

"Show X" is now reliably on par with grep. "Every call site" still gets a grep re-check in 3 of 4 runs, despite the instructions saying results need no re-checking: model trust, not information, is the limit.

- Recommended setup for Claude Code today: CLI via Bash (`allow: ["Bash(sqlang:*)"]`) plus a short syntax section in CLAUDE.md. Use MCP for clients without a shell.

So the token savings in the sections above are real per answer, but they do not automatically become savings per task. That depends on how many turns the agent needs, and today a grep-trained model trusts grep more.

```bash
ENABLE_TOOL_SEARCH=false python3 bench/llm_bench.py <repo> target/release/sqlang --model claude-sonnet-5 [--modes grep,sqlang]
```

## Random-target benchmark (`bench/bench_repo.py`)

Targets are sampled at random (seed 42, 5 per task) from what SQL-lang itself finds in the repo, and every SQL-lang answer is checked to be non-empty. Baselines use `git grep -n`, which respects `.gitignore` like an agent's grep tool. Tool **input and output** are counted on both sides.

| Repo | JS/TS files | naive / sqlang | best case / sqlang | best case / (sqlang + tool descriptions) | Median query latency |
|---|---:|---:|---:|---:|---:|
| small private service | 19 | 11.6× | 1.81× | 1.06× | 2 ms |
| private e2e test suite | 663 | 23.8× | 1.83× | 1.58× | 52 ms |
| vite (public) | 1 711 | 12.6× | 1.07× | 0.94× | 62 ms |
| private monorepo | 5 105 | 9.5× | 2.29× | 1.85× | 163 ms |

Median per-task ratio against the best case (>1 = SQL-lang cheaper):

| Task | small | e2e suite | vite | monorepo |
|---|---:|---:|---:|---:|
| 1. Show a test by name | — | 1.36× | 1.20× | 1.80× |
| 2. Show a function definition | 2.13× | 2.72× | 1.30× | 2.77× |
| 3. Find all call sites | 0.89× | 0.72× | 0.49× | 1.37× |
| 4. List tests in a file | — | 1.61× | 0.57× | 0.53× |

"Best case" is an oracle: it reads exactly the block ±5 lines, which a real agent has to guess. Real agents land somewhere between the two baselines.

Absolute token counts on Vite (mean per task, five samples each; totals sum all
20 tasks):

| Task | grep + whole file | grep + exact window | SQL-lang MCP |
|---|---:|---:|---:|
| Show a test by name | 6 293 | 648 | 522 |
| Show a function definition | 9 502 | 499 | 296 |
| Find all call sites | 83 | 83 | 180 |
| List tests in a file | 2 315 | 312 | 449 |
| **Total** | **90 965** | **7 708** | **7 237** |

The MCP tool descriptions add 938 tokens once per session, making the Vite
total 8 175 tokens. The best-case window baseline is then slightly cheaper
on this sample (7 708 tokens).

```bash
python3 bench/bench_repo.py <repo> target/release/sqlang [--samples 5] [--seed 42] [--json out.json]
```

## Other languages (`bench_repo.py --lang rust|go|py|cs`)

Same method on 6 repos in 4 languages. Tests are functions marked `extra.test` (`#[test]`, `TestX`, `def test_*`, `[Fact]`); the task-4 grep oracle is the test attribute plus the next line (`grep -A1`). Ratios are against the **ideal** grep agent (reads exactly the block), median over 5 random targets; >1 = SQL-lang cheaper.

| Language | Repo | Files | Show test | Show function | Call sites | Tests in file | **Total** | + tool descriptions | Median latency |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|
| Rust | sql-lang (this repo) | 62 | 1.99× | 2.00× | 2.10× | 1.40× | **1.90×** | 1.65× | 19 ms |
| Rust | private service | 175 | 1.71× | 2.06× | 1.58× | 1.47× | **2.10×** | 1.80× | 217 ms |
| Go | private service | 130 | 1.68× | 2.59× | 1.67× | 1.32× | **1.74×** | 1.55× | 22 ms |
| Python | private automation repo | 181 | 2.18× | 2.13× | 1.56× | 1.36× | **1.86×** | 1.57× | 42 ms |
| C# | private server | 845 | 1.63× | 3.20× | 2.23× | 1.46× | **1.98×** | 1.77× | 116 ms |
| C# | private server | 4,448 | 1.84× | 2.53× | 1.54× | 1.29× | **1.77×** | 1.53× | 710 ms |
| Java | spring-petclinic (public) | 50 | — | — | 1.3× | — | **1.96×** | — | 7 ms |
| Kotlin | ktor-samples (public) | 204 | — | — | 1.0× | — | **1.95×** | — | 16 ms |

- Java and Kotlin rows: measured by Codex on pinned public repos, full per-task numbers in [bench/java_kotlin.md](../bench/java_kotlin.md) (dashes = see that file; those columns there are against the naive baseline). Kotlin was measured before trailing-lambda calls became one row.
- **SQL-lang wins every task in every language here,** including the two list tasks it loses on JS/TS. Two reasons: grep for a short Rust / Go / C# identifier also hits signatures, comments and other uses, and test lists need the attribute line plus the name line, while SQL-lang returns one compact row per test.
- **Latency is the weak spot for C#.** tree-sitter is slower than oxc: 4 448 C# files take ~670 ms per query, against ~140 ms for 5 105 JS/TS files. A persistent index would fix it.

```bash
python3 bench/bench_repo.py <repo> target/release/sqlang --lang rust   # or go, py, cs; default js
```

## Hand-picked vite benchmark (`bench/bench.py`)

The first, smaller benchmark. Kept for history. Its targets were chosen by hand, including a 2000-line file that favors SQL-lang.

## Setup

- **Codebase:** [vitejs/vite](https://github.com/vitejs/vite) at `14c7399`, 615 `.ts` files.
- **Tokenizer:** `tiktoken` `cl100k_base`. This is not Claude's tokenizer, so absolute counts differ slightly; the ratios are what matter.
- **Counted:** tool output for the baselines, and tool input + output for SQL-lang. This slightly favors the baselines. `bench_repo.py` counts input on both sides.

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

## Traversal scaling

The token benchmark above measures output size. A separate local benchmark
measures runtime as generated JS/TS input grows:

```bash
cargo bench -p sqlang-lang-js --bench traversal --offline
```

It covers a one-line chain of 32–256 nested closures and 500–4000 sibling
calls. For each size it times `extract_spans` (parser plus AST walk) and a
selective, uncached SQL-lang query. Five warmed samples are taken in release
mode; the median is reported in microseconds per run and nanoseconds per input
byte. The benchmark fails if the largest case grows more than 3× faster than
the input byte count. This is a broad regression guard, not a proof of linear
complexity or a stable cross-machine timing target.

For filters on fields such as `name`, the selective query materializes source
text only for matching rows. Filters that inspect `text` need the text before
matching. A query returning every block in a deeply nested file can still
produce quadratic output: each outer block contains the inner blocks' text.
