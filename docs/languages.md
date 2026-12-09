# Architecture and adding a language

## Crates

```
sqlang-cli ──► sqlang-core ◄── sqlang-lang-js (oxc)
     │                     ◄── sqlang-lang-py (tree-sitter)
     │                     ◄── sqlang-lang-c / sqlang-lang-cpp (tree-sitter)
     │                     ◄── sqlang-lang-docker (logical instructions)
     │                     ◄── sqlang-lang-<id> (your parser)
     └── registers backends behind cargo features
```

| Crate | Owns | Depends on a parser? |
|---|---|---|
| `sqlang-core` | `Category`, `KindDef`, query lexer / parser, evaluator, field selection, file walk (`ignore` + `globset`), parallel scan (`rayon`), file metadata, `Language` trait, `Registry` | No |
| `sqlang-lang-js` | JS / TS / JSX / TSX → rows, via [oxc](https://oxc.rs) | oxc |
| `sqlang-lang-py` | `.py` / `.pyi` → functions, methods, classes, lambdas, calls, assignments | tree-sitter-python |
| `sqlang-lang-c` / `sqlang-lang-cpp` | C / C++ declarations, types, calls and preprocessor definitions | tree-sitter-c / tree-sitter-cpp |
| `sqlang-lang-docker` | Dockerfile / Containerfile → stages, variables, instructions | No |
| `sqlang-cli` | `sqlang` binary: CLI and `sqlang mcp` | No |

## Query pipeline

1. `parse` turns the query string into a `Query`.
2. The walker lists files under `cwd` that match `FROM` and respect `.gitignore`.
3. Files are scanned in parallel. Each file goes to the backend that owns its extension, which returns `CodeNode`s.
4. The core attaches `meta`, filters by entity kind and `WHERE`.
5. `ORDER BY`, then `LIMIT`. Without `ORDER BY`, files are processed in batches of 256 so `LIMIT` stops early.
6. `Output::projected()` applies the field list.

Backends only map their AST to `CodeNode`. Filtering, metadata, ordering and output are shared.

C and C++ parse the source without running the preprocessor. Common Apple
annotation macros around C declarations are recovered, but macro-heavy C++
headers (notably libc++) can lose their enclosing class or namespace and some
rows may be incomplete or classified as free functions.

Dockerfile parsing covers ordinary instructions and `\\` continuations. It
does not interpret shell code or Dockerfile heredocs. Dockerfile writes are
disabled; Python uses tree-sitter syntax errors to reject invalid writes.

## Adding a language

Example sketch with a hypothetical parser. The implemented Python backend is
in [`crates/sqlang-lang-py`](../crates/sqlang-lang-py).

### 1. Create the crate

```toml
# crates/sqlang-lang-py/Cargo.toml
[package]
name = "sqlang-lang-py"
version.workspace = true
edition.workspace = true
license.workspace = true

[dependencies]
sqlang-core.workspace = true
my_python_parser = "1"
```

Add `sqlang-lang-py = { path = "crates/sqlang-lang-py" }` to `[workspace.dependencies]` in the root `Cargo.toml`.

### 2. Implement `Language`

```rust
use std::collections::BTreeMap;
use std::path::Path;
use sqlang_core::{Category, CodeNode, KindDef, Language, LineIndex, Value};

pub struct Python;

/// Every kind this backend emits. Names follow docs/kinds.md.
const KINDS: &[KindDef] = &[
    KindDef::new("call", Category::Call, "call"),
    KindDef::new("function", Category::Function, "def at module level"),
    KindDef::new("method", Category::Function, "def inside a class"),
    KindDef::new("lambda", Category::Function, "lambda"),
    KindDef::new("class", Category::Type, "class"),
    KindDef::new("variable", Category::Variable, "assignment"),
];

impl Language for Python {
    fn id(&self) -> &'static str { "py" }
    fn extensions(&self) -> &'static [&'static str] { &["py", "pyi"] }
    fn kinds(&self) -> &'static [KindDef] { KINDS }
    fn version(&self) -> &'static str { concat!(env!("CARGO_PKG_VERSION"), "+1") } // bump on row changes

    fn extract(&self, path: &Path, source: &str) -> Result<Vec<CodeNode>, String> {
        let ast = my_python_parser::parse(source).map_err(|e| e.to_string())?;
        let lines = LineIndex::new(source);
        let mut out = Vec::new();
        for def in ast.function_defs() {
            let (line, column) = lines.position(def.start);
            let (end_line, end_column) = lines.position(def.end);
            out.push(CodeNode {
                kind: if def.in_class { "method" } else { "function" },
                category: Category::Function,
                lang: "py",
                name: def.name.clone(),
                args: def.params.iter().map(|p| Value::from(p.as_str())).collect(),
                generics: def.type_params.iter().map(|t| t.source.clone()).collect(), // PEP 695
                text: source[def.start..def.end].to_owned(),
                file: path.to_path_buf(),
                start: def.start, end: def.end, // byte range of `text`, used by the cache
                line, column, end_line, end_column,
                meta: BTreeMap::new(), // filled by the core
                extra: BTreeMap::from([("decorated".into(), Value::Bool(def.has_decorators))]),
            });
        }
        Ok(out)
    }
}
```

Rules for `extract`:

- **Fill `name_span` and `stmt_span`** so write statements work. `name_span` is the byte range of the renameable name. `stmt_span` is the whole statement that holds only this node (`export ...`, `const x = ...;`, `call();`, a class member); leave it `None` for nodes that cannot be removed on their own (arguments, one of several declarators). Without them, `SET name` and `DELETE` refuse the node.
- **Override `check`** if your parser recovers from errors. Write statements use it to refuse changes that break a file. The default only catches failures of `extract_spans`.
- **Implement `starts_with_doc_comment` and `leading_doc_span`** when the language has documentation comments. UPDATE / UPSERT uses them to replace an attached old comment only when the replacement introduces a new one. Keep comment syntax in the backend; the core helpers `starts_doc_comment` and `attached_doc_span` accept language-specific delimiters.

- **Declare every kind in `kinds()`** and emit only declared kinds. A test should check this (see `every_emitted_kind_is_declared` in `tests/kinds.rs`).
- **Name kinds by the convention in [kinds.md](kinds.md).** Reuse `struct`, `method`, `interface` and so on wherever the concept matches. Pick the category that fits: Rust `struct` → `Type`, `impl` → `Module`, `macro_rules!` call → `Call`. The category is what keeps queries portable.
- **Fill `generics`** with the source text of each type parameter, constraints included.
- **Use the `args` conventions.** Literals become values, callbacks / lambdas become `"<fn>"`, anything else becomes its source text. See [fields.md](fields.md#call-arguments).
- **Get positions from `LineIndex::position(byte_offset)`.** It returns 1-based line and char column. Pass the end offset as is (exclusive).
- **Put language-only data in `extra`**, never in new top-level fields.
- **Leave `meta` empty.** The core fills it.
- **Return `Err`** only when the file cannot be used at all. The core turns it into a warning and continues.
- **Thread safety:** `extract` runs on many threads at once, so the type must be `Send + Sync`. Keep per-file state inside `extract`.

### 3. Register it in the CLI

```toml
# crates/sqlang-cli/Cargo.toml
[features]
default = ["lang-js", "lang-py"]
lang-py = ["dep:sqlang-lang-py"]

[dependencies]
sqlang-lang-py = { workspace = true, optional = true }
```

```rust
// crates/sqlang-cli/src/main.rs, fn registry()
#[cfg(feature = "lang-py")]
let registry = registry.register(sqlang_lang_py::Python);
```

### 4. Test it

- Add focused backend tests under `crates/sqlang-lang-<id>/tests/` and shared behavior to `crates/sqlang-cli/tests/conformance.rs`.
- Create source fixtures in temporary directories, not `examples/`: files added there change what existing glob-based tests match.
- Cover every kind, `args` conventions, exact positions on a multi-line node, and a file with a syntax error (must become a warning).
- Run `cargo test --workspace` and `cargo clippy --workspace --all-targets -- -D warnings`.

## Candidate parsers

| Language | Crate |
|---|---|
| Python | implemented with `tree-sitter-python` |
| Rust | `syn` (full) or `ra_ap_syntax` |
| Go, Java, C#, C, C++, others | `tree-sitter` + grammar crate |
| CSS | `lightningcss` |
