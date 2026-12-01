"""Token cost of code-navigation tasks: plain agent tools vs SQL-lang MCP.

Usage: python3 bench/bench.py <repo-root> <sqlang-binary> [out.json]
See docs/benchmark.md. Requires: pip install tiktoken
"""
import json, subprocess, sys, tiktoken
ROOT = sys.argv[1]; BIN = sys.argv[2]
OUT = sys.argv[3] if len(sys.argv) > 3 else None
enc = tiktoken.get_encoding("cl100k_base")
tok = lambda s: len(enc.encode(s))
sh = lambda c: subprocess.run(c, shell=True, cwd=ROOT, capture_output=True, text=True).stdout

def read_full(path):           # Claude Code Read tool: cat -n, max 2000 lines
    return sh(f"cat -n {path} | head -2000")
def read_window(path, line, n=60):
    start = max(1, line - 10)
    return sh(f"cat -n {path} | sed -n '{start},{start+n-1}p'")

def mcp(sql, include_text=True):
    reqs = [
        {"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"b","version":"0"}}},
        {"jsonrpc":"2.0","id":2,"method":"tools/list"},
        {"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"query","arguments":{"sql":sql,"include_text":include_text}}},
    ]
    out = subprocess.run([BIN, "mcp"], cwd=ROOT, input="\n".join(map(json.dumps, reqs))+"\n", capture_output=True, text=True).stdout.splitlines()
    res = json.loads(out[2])["result"]
    assert not res["isError"], res
    call = json.dumps({"sql": sql, "include_text": include_text})
    return call, res["content"][0]["text"], json.loads(out[1])["result"]["tools"][0]

SPEC = "packages/vite/src/node/server/middlewares/__tests__/static.spec.ts"
UTILS = "packages/vite/src/node/utils.ts"
TNAME = "treats query syntax as part of the file path"

tasks = []
# 1. test body by name
g = sh(f"grep -rn --include='*.ts' \"{TNAME}\" packages")
tasks.append(("1. Тело теста по имени",
  [g, read_full(SPEC)], [g, read_window(SPEC, 164)],
  mcp(f"SELECT call AS c (path, line, text) FROM '*.spec.ts' WHERE c.name = 'test' AND c.args[0] = '{TNAME}' LIMIT 1")))
# 2. function definition
g = sh("grep -rn --include='*.ts' 'function normalizePath' packages")
tasks.append(("2. Определение функции",
  [g, read_full(UTILS)], [g, read_window(UTILS, 239)],
  mcp("SELECT function AS f (path, line, text) FROM '*.ts' WHERE f.name = 'normalizePath' LIMIT 1")))
# 3. all call sites, locations only
g = sh("grep -rn --include='*.ts' 'normalizePath(' packages")
tasks.append(("3. Все вызовы функции (места)",
  [g], [g],
  mcp("SELECT call AS c (path, line, column) FROM '*.ts' WHERE c.name = 'normalizePath'")))
# 4. list tests in a file
g = sh(f"grep -nE \"^\\s*(test|it|describe)\\(\" {SPEC}")
tasks.append(("4. Список тестов в файле",
  [read_full(SPEC)], [g],
  mcp(f"SELECT call AS c (name, args, line) FROM '*.spec.ts' WHERE (c.name = 'test' OR c.name = 'describe') AND c.path LIKE '%static.spec.ts'")))

rows = []
for name, typ, eco, (call, result, tool) in tasks:
    t, e, s = sum(map(tok, typ)), sum(map(tok, eco)), tok(call) + tok(result)
    rows.append((name, t, len(typ), e, len(eco), s))
    print(f"{name:34} typical={t:6} ({len(typ)} calls)  econ={e:6} ({len(eco)} calls)  sqlang={s:6} (1 call)")
print("tool schema tokens (one-time):", tok(json.dumps(tool)))
if OUT:
    json.dump(rows, open(OUT, "w"))
# sample row size for diagnosis
r = json.loads(mcp("SELECT call AS c (path, line, column) FROM '*.ts' WHERE c.name = 'normalizePath'")[1])
print("task3 rows:", r["count"], "warnings:", len(r["warnings"]), "warning tokens:", tok(json.dumps(r["warnings"])))
print("grep task3 lines:", len(sh("grep -rn --include='*.ts' 'normalizePath(' packages").splitlines()))
