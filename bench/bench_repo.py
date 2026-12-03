"""Token cost of code navigation on any git repo: grep + Read vs SQL-lang MCP.

Unlike bench.py (hand-picked targets in vite), targets here are sampled at
random with a fixed seed, so no strategy gets a favorable pick.

Usage: python3 bench/bench_repo.py <repo> <sqlang-binary> [--samples N] [--seed S] [--json out.json]
Requires: pip install tiktoken; git in PATH.

Strategies per task (tool input AND output are counted for all of them):
  typical     git grep -n, then Read the whole file (cat -n, max 2000 lines)
  oracle      git grep -n, then Read exactly the block +-5 lines (best case;
              a real agent has to guess this window)
  sqlang      one MCP `query` call with a field list
"""
import argparse, json, os, random, statistics, subprocess, time
import tiktoken

ap = argparse.ArgumentParser()
ap.add_argument("repo"); ap.add_argument("bin")
ap.add_argument("--samples", type=int, default=5)
ap.add_argument("--seed", type=int, default=42)
ap.add_argument("--json")
ap.add_argument("--lang", default="js", choices=["js", "py", "rust", "go", "cs", "java", "kotlin"], help="language of the repo")
ap.add_argument("--format", default="compact", choices=["compact", "json"], help="MCP response format")
a = ap.parse_args()
ROOT, BIN = os.path.abspath(a.repo), os.path.abspath(a.bin)
FORMAT = a.format
enc = tiktoken.get_encoding("cl100k_base")
tok = lambda s: len(enc.encode(s, disallowed_special=()))
rng = random.Random(a.seed)
# Per language: file globs; how tests look; grep pattern an agent would use to
# list the tests of a file (the oracle for task 4).
LANGS = {
    "js": {"ext": ["*.ts", "*.tsx", "*.js", "*.jsx", "*.mts", "*.cts", "*.mjs", "*.cjs"],
           "test_list_grep": r"^\s*(test|it|describe)(\.\w+)?\("},
    "py": {"ext": ["*.py"], "test_list_grep": r"^\s*(async\s+)?def test"},
    # Rust / C#: the attribute line, plus the next line (-A1) for the name.
    "rust": {"ext": ["*.rs"], "test_list_grep": r"#\[(tokio::)?test", "after": 1},
    "go": {"ext": ["*.go"], "test_list_grep": r"^func (Test|Benchmark|Fuzz)"},
    "cs": {"ext": ["*.cs"], "test_list_grep": r"\[(Fact|Theory|Test|TestCase|TestMethod)\b", "after": 1},
    "java": {"ext": ["*.java"], "test_list_grep": r"@(?:Test|ParameterizedTest|RepeatedTest)\b", "after": 1},
    "kotlin": {"ext": ["*.kt", "*.kts"], "test_list_grep": r"@(?:Test|ParameterizedTest|RepeatedTest)\b", "after": 1},
}
EXT = LANGS[a.lang]["ext"]
GLOBS = ", ".join(f"'{e}'" for e in EXT)


def sh(args):
    return subprocess.run(args, cwd=ROOT, capture_output=True, text=True).stdout


def sql_json(q):
    r = subprocess.run([BIN, "--json", q], cwd=ROOT, capture_output=True, text=True)
    return json.loads(r.stdout or "[]")


class Mcp:
    """One long-lived server, like a real agent session."""
    def __init__(self):
        self.p = subprocess.Popen([BIN, "mcp"], cwd=ROOT, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        self.id = 0
        self.req("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "bench", "version": "0"}})
        self.tools = self.req("tools/list", {})["tools"]

    def req(self, method, params):
        self.id += 1
        self.p.stdin.write(json.dumps({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params}) + "\n")
        self.p.stdin.flush()
        return json.loads(self.p.stdout.readline())["result"]

    def query(self, q):
        args = {"sql": q} | ({"format": FORMAT} if FORMAT != "compact" else {})
        t0 = time.time()
        res = self.req("tools/call", {"name": "query", "arguments": args})
        ms = (time.time() - t0) * 1000
        assert not res["isError"], res["content"][0]["text"]
        # An empty answer would be cheap and useless: every sampled target exists.
        text = res["content"][0]["text"]
        count = res["structuredContent"]["count"] if "structuredContent" in res else int(text.split(" ", 1)[0])
        assert count > 0, f"no rows for {q}"
        return tok(json.dumps(args)) + tok(res["content"][0]["text"]), ms


def grep_cost(needle, word=False):
    args = ["git", "grep", "-n", "-I", "-F"] + (["-w"] if word else []) + ["-e", needle, "--"] + EXT
    call = json.dumps({"pattern": needle, "output_mode": "content", "-n": True})
    return tok(call) + tok(sh(args))


def read_cost(path, start=None, end=None):
    call = json.dumps({"file_path": os.path.join(ROOT, path)} | ({"offset": start, "limit": end - start + 1} if start else {}))
    with open(os.path.join(ROOT, path), errors="replace") as f:
        lines = f.read().split("\n")
    if start is None:
        start, end = 1, min(len(lines), 2000)
    start, end = max(1, start), min(len(lines), end)
    body = "".join(f"{i:6}\t{lines[i - 1]}\n" for i in range(start, end + 1))
    return tok(call) + tok(body)


WINDOW = 50   # lines per Read when an agent guesses (Claude Code agents typically use 30-100)
CTX = 10      # grep -C

def grep_window(path, start, end, g):
    """grep, then Read WINDOW lines from the hit; more Reads until the block is covered."""
    cost, calls, pos = g, 1, max(1, start - 5)
    while True:
        cost += read_cost(path, pos, pos + WINDOW - 1)
        calls += 1
        if pos + WINDOW - 1 >= end:
            return cost, calls
        pos += WINDOW

def grep_context(needle, path, start, end, word=False):
    """grep -C CTX (one call); if the block is longer than the context, Read the rest."""
    args = ["git", "grep", "-n", "-I", "-F", f"-C{CTX}"] + (["-w"] if word else []) + ["-e", needle, "--"] + EXT
    cost = tok(json.dumps({"pattern": needle, "output_mode": "content", "-n": True, "-C": CTX})) + tok(sh(args))
    calls = 1
    if end > start + CTX:
        cost += read_cost(path, start + CTX + 1, end + 5)
        calls += 1
    return cost, calls

real = {}

def record_real(task, gw, gc, sq):
    real.setdefault(task, []).append((gw[0], gw[1], gc[0], gc[1], sq))


def sample(rows, n):
    rows = list(rows)
    rng.shuffle(rows)
    return rows[:n]


def esc(s):
    return s.replace("\\", "\\\\").replace("'", "\\'")


mcp = Mcp()
desc_tokens = tok(json.dumps(mcp.tools))
results = {}
latency = []

def record(task, typ, orc, sq, ms):
    results.setdefault(task, []).append((typ, orc, sq))
    latency.append(ms)

# 1. Show a test by name. JS tests are calls (`test('name', fn)`); in the other
# languages they are functions marked extra.test by the backend.
if a.lang == "js":
    tests = [dict(r, key=r["args"][0]) for r in sql_json(f"SELECT call AS c (args, path, line, endLine) FROM {GLOBS} WHERE (c.name = 'test' OR c.name = 'it') AND c.args[0] LIKE '%'")
             if isinstance(r["args"][0], str) and "\n" not in r["args"][0] and len(r["args"][0]) > 8]
    test_query = lambda k: f"SELECT call AS c (path, line, text) FROM {GLOBS} WHERE (c.name = 'test' OR c.name = 'it') AND c.args[0] = '{esc(k)}' LIMIT 1"
else:
    tests = [dict(r, key=r["name"]) for r in sql_json(f"SELECT function AS f (name, path, line, endLine) FROM {GLOBS} WHERE f.extra.test")]
    test_query = lambda k: f"SELECT function AS f (path, line, text) FROM {GLOBS} WHERE f.extra.test AND f.name = '{esc(k)}' LIMIT 1"
for t in sample(tests, a.samples):
    name = t["key"]
    g = grep_cost(name, word=a.lang != "js")
    sq, ms = mcp.query(test_query(name))
    record("1. Show a test by name", g + read_cost(t["path"]), g + read_cost(t["path"], t["line"] - 5, t["endLine"] + 5), sq, ms)
    record_real("1. Show a test by name", grep_window(t["path"], t["line"], t["endLine"], g),
                grep_context(name, t["path"], t["line"], t["endLine"], word=a.lang != "js"), sq)

# 2. Show a function definition (unique names only, so "the" definition exists)
fns = sql_json(f"SELECT function AS f (name, path, line, endLine) FROM {GLOBS} WHERE f.name != '<anonymous>'")
counts = {}
for f in fns:
    counts[f["name"]] = counts.get(f["name"], 0) + 1
fns = [f for f in fns if counts[f["name"]] == 1 and len(f["name"]) > 3]
for f in sample(fns, a.samples):
    g = grep_cost(f["name"], word=True)
    sq, ms = mcp.query(f"SELECT function AS f (path, line, text) FROM {GLOBS} WHERE f.name = '{esc(f['name'])}' LIMIT 1")
    record("2. Show a function definition", g + read_cost(f["path"]), g + read_cost(f["path"], f["line"] - 5, f["endLine"] + 5), sq, ms)
    record_real("2. Show a function definition", grep_window(f["path"], f["line"], f["endLine"], g),
                grep_context(f["name"], f["path"], f["line"], f["endLine"], word=True), sq)

# 3. Find all call sites of a function with 2+ calls (locations only: grep output
# is the answer). A call counts by its last callee segment (extra.method) so
# `self.load()` / `obj.Load()` count for `load` / `Load` in every language.
calls = sql_json(f"SELECT call AS c (name, extra.method) FROM {GLOBS} WHERE c.name LIKE '%'")
cc = {}
for c in calls:
    key = (c.get("extra") or {}).get("method") or c["name"]
    cc[key] = cc.get(key, 0) + 1
names = {f["name"] for f in fns}
callees = [n for n, k in cc.items() if k >= 2 and n in names]
for n in sample(sorted(callees), a.samples):
    g = grep_cost(n + "(")
    sq, ms = mcp.query(f"SELECT call AS c (path, line, column) FROM {GLOBS} WHERE c.name = '{esc(n)}' OR c.extra.method = '{esc(n)}'")
    record("3. Find all call sites", g, g, sq, ms)

# 4. List tests in a file (names + lines); a grep of test lines is the oracle.
spec_files = sorted({t["path"] for t in tests})
pattern = LANGS[a.lang]["test_list_grep"]
for p in sample(spec_files, a.samples):
    after = LANGS[a.lang].get("after", 0)
    g = sh(["grep", "-nE", pattern] + ([f"-A{after}"] if after else []) + [p])
    oracle = tok(json.dumps({"pattern": pattern, "path": p} | ({"-A": after} if after else {}))) + tok(g)
    if a.lang == "js":
        q = f"SELECT call AS c (name, args, line) FROM {GLOBS} WHERE (c.name = 'test' OR c.name = 'it' OR c.name = 'describe') AND c.path = '{esc(p)}'"
    else:
        q = f"SELECT function AS f (name, line) FROM {GLOBS} WHERE f.extra.test AND f.path = '{esc(p)}'"
    sq, ms = mcp.query(q)
    record("4. List tests in a file", read_cost(p), oracle, sq, ms)

# Separate planner + execution latency sample; this is not part of token totals.
explain_latency = []
for _ in range(a.samples):
    t0 = time.perf_counter()
    response = mcp.req("tools/call", {"name": "query", "arguments": {"sql": f"EXPLAIN ANALYZE SELECT function AS f FROM {GLOBS} WHERE f.name LIKE '%' LIMIT 1"}})
    assert not response["isError"], response["content"][0]["text"]
    explain_latency.append((time.perf_counter() - t0) * 1000)
mcp.p.stdin.close()

# ---- report ----
files = len([l for l in sh(["git", "ls-files", "--"] + EXT).splitlines()])
print(f"\n## {os.path.basename(ROOT)} — {files} {a.lang} files, {a.samples} samples/task, seed {a.seed}\n")
print("| Task | n | typical | oracle | sqlang | typical/sqlang | oracle/sqlang |")
print("|---|---:|---:|---:|---:|---:|---:|")
tot = [0, 0, 0]
summary = {}
for task, rows in results.items():
    typ, orc, sq = (statistics.mean(r[i] for r in rows) for i in range(3))
    ratios_t = [r[0] / r[2] for r in rows]
    ratios_o = [r[1] / r[2] for r in rows]
    tot = [tot[0] + sum(r[0] for r in rows), tot[1] + sum(r[1] for r in rows), tot[2] + sum(r[2] for r in rows)]
    summary[task] = {"n": len(rows), "typical": typ, "oracle": orc, "sqlang": sq,
                     "median_typical_ratio": statistics.median(ratios_t), "median_oracle_ratio": statistics.median(ratios_o)}
    print(f"| {task} | {len(rows)} | {typ:,.0f} | {orc:,.0f} | {sq:,.0f} | {statistics.median(ratios_t):.1f}× | {statistics.median(ratios_o):.2f}× |")
print(f"| **Total** | | {tot[0]:,} | {tot[1]:,} | {tot[2]:,} | {tot[0]/tot[2]:.1f}× | {tot[1]/tot[2]:.2f}× |")
print(f"\nRatios per task are medians over samples; >1 means SQL-lang is cheaper.")
print(f"\nGrep-based agent (realistic): grep + Read {WINDOW}-line windows, or grep -C{CTX} + Read of the rest. Calls = tool calls.\n")
print(f"| Task | grep+window tokens (calls) | grep -C tokens (calls) | sqlang (1 call) | window/sqlang | -C/sqlang |")
print("|---|---:|---:|---:|---:|---:|")
for task, rows in real.items():
    m = lambda i: statistics.mean(r[i] for r in rows)
    print(f"| {task} | {m(0):,.0f} ({m(1):.1f}) | {m(2):,.0f} ({m(3):.1f}) | {m(4):,.0f} | "
          f"{statistics.median(r[0] / r[4] for r in rows):.2f}× | {statistics.median(r[2] / r[4] for r in rows):.2f}× |")
    summary.setdefault(task, {})["grep_window"] = {"tokens": m(0), "calls": m(1), "median_ratio": statistics.median(r[0] / r[4] for r in rows)}
    summary[task]["grep_context"] = {"tokens": m(2), "calls": m(3), "median_ratio": statistics.median(r[2] / r[4] for r in rows)}
print(f"Session overhead: MCP tool descriptions = {desc_tokens} tokens (query + mutate), once per session; total incl. overhead = {tot[2] + desc_tokens:,}.")
print(f"Query latency (warm MCP server): median {statistics.median(latency):.0f} ms, max {max(latency):.0f} ms.")
print(f"EXPLAIN ANALYZE latency (warm MCP server): median {statistics.median(explain_latency):.0f} ms over {len(explain_latency)} samples.")
if a.json:
    json.dump({"repo": os.path.basename(ROOT), "files": files, "tasks": summary, "total": tot, "tool_desc": desc_tokens,
               "latency_ms": latency, "explain_analyze_latency_ms": explain_latency, "explain_analyze_median_ms": statistics.median(explain_latency)}, open(a.json, "w"), indent=2)
