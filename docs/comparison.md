# SQL-lang vs similar tools

## CodeQL

[CodeQL](https://codeql.github.com) is the closest idea: treat code as data and query it. The two tools have different goals.

| | CodeQL | SQL-lang |
|---|---|---|
| Purpose | Find vulnerabilities and bugs (security analysis) | Help AI agents navigate code with less context |
| Query language | QL: Datalog-style logic language with classes and predicates | SQL subset (`SELECT ... FROM ... WHERE`) that LLMs already know |
| Setup per repo | `codeql database create`: runs an extractor, and for compiled languages a build. Minutes to hours | None. Files are parsed on each query |
| Speed to first result | After database build | Milliseconds to seconds |
| Analysis depth | Semantic: types, call graph, data flow, taint tracking across files | Syntactic: AST nodes in one file, no type or cross-file info |
| Output | SARIF alerts, result tables | Code blocks with `path:line:column`, JSON, MCP |
| Languages | ~10 mature ones (C/C++, C#, Go, Java/Kotlin, JS/TS, Python, Ruby, Swift, ...) | JS/TS, Python, Rust, Go, C#, Java, Kotlin, C, C++, Dockerfile; pluggable backends |
| License | Free for open-source and research; commercial use needs GitHub Advanced Security | MIT |

### Same query in both

"Find the test named `simple test`":

```ql
import javascript

from CallExpr c
where c.getCalleeName() = "test"
  and c.getArgument(0).getStringValue() = "simple test"
select c, "test definition"
```

```sql
SELECT call AS c FROM '*.test.ts' WHERE c.name = 'test' AND c.args[0] = 'simple test'
```

### When to use which

- **"Can user input reach this SQL call?"** CodeQL. It needs data flow, which SQL-lang does not have.
- **"Show me the test / function / call sites for X"** in an agent loop: SQL-lang. There is no database to build or keep up to date, results come back fast, and the output is shaped for a context window.
- **On every CI run:** CodeQL for security scanning. SQL-lang is not a linter.

## Other tools

| Tool | Approach | Compared with SQL-lang |
|---|---|---|
| `grep` / `ripgrep` | Text search | Fastest and works on any language, but knows no structure. Misses multi-line matches and matches comments and strings. You still need a second step to read the block |
| [ast-grep](https://ast-grep.github.io) | Code-shaped patterns (`test($NAME, $$$)`) over tree-sitter | Closest in spirit, with many languages and rewriting. Patterns are code, not queries: no `ORDER BY`, file metadata or field selection |
| [Semgrep](https://semgrep.dev) | Code-shaped patterns plus rules, some data flow | Built for linting and security rules in CI. Heavier, and its output is findings, not code blocks |
| tree-sitter queries | S-expression patterns over concrete syntax trees | Powerful but low-level; you write grammar node names per language |
| LSP (go to definition, references) | Compiler-backed semantic navigation | Exact for symbols, but needs a running language server per project, and it has no filtering language |

## Where SQL-lang fits

1. **Built for agents.** The design goal is output size (field selection, `<fn>` collapsing, relative paths), and MCP comes built in.
2. **Syntax LLMs already know.** SQL needs no learning, and the MCP tool description is the whole manual.
3. **Nothing to set up.** No database, no build, no language server. Point it at a directory.
4. **Syntactic by default, semantic when you bring an index.** With `--scip` (from rust-analyzer, scip-typescript, ...), rows carry symbols and `RENAME` follows the compiler's name resolution. Data flow and taint are still CodeQL territory.
