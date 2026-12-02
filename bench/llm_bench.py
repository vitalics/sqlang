"""Real-agent benchmark: Claude Code answering code questions with grep tools
vs with the SQL-lang MCP server. Same model, same prompts, real token usage.

Usage: python3 bench/llm_bench.py <repo> <sqlang-binary> [--model claude-sonnet-5] [--tasks vite] [--json out.json]

Each run is `claude -p` with user settings, hooks, skills and other MCP
servers disabled, so the only difference between modes is the toolset:
  grep    Grep, Glob, Read
  sqlang  mcp__sqlang__query (no Grep / Glob / Read)
  cli     Bash restricted to the sqlang binary; the syntax is given in the
          system prompt, as a short CLAUDE.md section would (no MCP schema,
          no ToolSearch turn)
Costs real money: every run is billed to the logged-in account.
"""
import argparse, json, os, re, subprocess, sys, tempfile, time

ap = argparse.ArgumentParser()
ap.add_argument("repo"); ap.add_argument("bin")
ap.add_argument("--model", default="claude-sonnet-5")
ap.add_argument("--tasks", default="vite")
ap.add_argument("--modes", default="grep,sqlang")
ap.add_argument("--max-turns", type=int, default=15)
ap.add_argument("--json")
a = ap.parse_args()
REPO, BIN = os.path.abspath(a.repo), os.path.abspath(a.bin)

# (id, prompt, checker(answer) -> bool). Prompts never mention a tool.
TASKS = {
    "vite": [
        ("define",
         "Where is the function `normalizePath` defined? Answer with path:line only.",
         lambda t: "packages/vite/src/node/utils.ts:239" in t),
        ("test-body",
         "Show the full source code of the test named 'treats query syntax as part of the file path'. "
         "Answer with the file path on the first line, then the code.",
         lambda t: "static.spec.ts" in t and "safeModulePaths: new Set([safeFilePath])" in t and "`${safeFilePath}?baz`" in t),
        ("call-sites",
         "List every call site of `isFileServingAllowed` (calls only, not definitions) as path:line, one per line.",
         lambda t: all(f"dev.spec.ts:{n}" in t for n in (371, 372, 373, 374, 396, 397, 398))),
    ],
}

SYSTEM = "You are answering a question about the code repository in the current directory. Use the available tools. Be concise."
DENY_ALWAYS = "Bash,Edit,Write,NotebookEdit,WebFetch,WebSearch,Task,Agent,TodoWrite"
MODES = {
    "grep": {"allowed": "Grep,Glob,Read", "denied": DENY_ALWAYS, "mcp": None},
    "sqlang": {"allowed": "mcp__sqlang__query", "denied": DENY_ALWAYS + ",Grep,Glob,Read,LS",
               "mcp": {"mcpServers": {"sqlang": {"command": BIN, "args": ["mcp"]}}}},
}


def run(prompt, mode):
    m = MODES[mode]
    cmd = ["claude", "-p", "--output-format", "json", "--no-session-persistence",
           "--setting-sources", "", "--strict-mcp-config", "--disable-slash-commands",
           "--model", a.model, "--max-turns", str(a.max_turns),
           "--append-system-prompt", SYSTEM + ("\n\n" + m["system"] if m.get("system") else ""),
           # `=` form: these options are variadic and would swallow the next argument.
           f"--allowedTools={m['allowed']}", f"--disallowedTools={m['denied']}"]
    if m["mcp"]:
        f = tempfile.NamedTemporaryFile("w", suffix=".json", delete=False)
        json.dump(m["mcp"], f)
        f.close()
        cmd += [f"--mcp-config={f.name}"]
    t0 = time.time()
    p = subprocess.run(cmd, input=prompt, cwd=REPO, capture_output=True, text=True, timeout=900)
    wall = time.time() - t0
    try:
        d = json.loads(p.stdout)
    except json.JSONDecodeError:
        return {"error": (p.stdout + p.stderr)[-500:], "wall_s": wall}
    u = d.get("usage") or {}
    return {
        "answer": d.get("result", ""),
        "is_error": d.get("is_error"),
        "turns": d.get("num_turns"),
        "cost": d.get("total_cost_usd") or 0,
        "input": (u.get("input_tokens") or 0) + (u.get("cache_creation_input_tokens") or 0) + (u.get("cache_read_input_tokens") or 0),
        "cache_read": u.get("cache_read_input_tokens") or 0,
        "output": u.get("output_tokens") or 0,
        "wall_s": round(wall, 1),
    }


def cli_instructions():
    """The MCP tool description, rewritten for the shell: same content, same size."""
    req = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}) + "\n"
    out = subprocess.run([BIN, "mcp"], input=req, capture_output=True, text=True).stdout
    desc = json.loads(out)["result"]["tools"][0]["description"]
    return (f"Search code with the shell command: {BIN} --compact \"<SQL>\" (run it in the repo root; "
            f"output = rows with path:line). It is the only search tool available.\n" + desc)


MODES["cli"] = {"allowed": f"Bash({BIN}:*)", "denied": DENY_ALWAYS.replace("Bash,", "") + ",Grep,Glob,Read,LS",
                "mcp": None, "system": cli_instructions()}

results = []
for tid, prompt, check in TASKS[a.tasks]:
    for mode in a.modes.split(","):
        r = run(prompt, mode)
        r.update(task=tid, mode=mode, correct=bool(r.get("answer")) and check(r.get("answer", "")))
        results.append(r)
        print(f"{tid:11} {mode:7} correct={r['correct']!s:5} turns={r.get('turns')} in={r.get('input')} "
              f"out={r.get('output')} ${r.get('cost', 0):.3f} {r.get('wall_s', 0):.0f}s" + (f"  ERROR {r['error'][:120]}" if 'error' in r else ""),
              flush=True)

print("\n| Task | Mode | Correct | Turns | Input tokens | Output tokens | Cost | Time |")
print("|---|---|---|---:|---:|---:|---:|---:|")
for r in results:
    print(f"| {r['task']} | {r['mode']} | {'✅' if r['correct'] else '❌'} | {r.get('turns')} | {r.get('input', 0):,} | {r.get('output', 0):,} | ${r.get('cost', 0):.3f} | {r.get('wall_s')} s |")
for mode in a.modes.split(","):
    rs = [r for r in results if r["mode"] == mode]
    print(f"| **{mode} total** | | {sum(r['correct'] for r in rs)}/{len(rs)} | {sum(r.get('turns') or 0 for r in rs)} | "
          f"{sum(r.get('input', 0) for r in rs):,} | {sum(r.get('output', 0) for r in rs):,} | ${sum(r.get('cost', 0) for r in rs):.3f} | "
          f"{sum(r.get('wall_s', 0) for r in rs):.0f} s |")
if a.json:
    json.dump(results, open(a.json, "w"), indent=2)
