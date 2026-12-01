# Architecture and adding a language

## Crates

```
sqlang-cli ──► sqlang-core ◄── sqlang-lang-js (oxc)
     │                     ◄── sqlang-lang-<id> (your parser)
     └── registers backends behind cargo features
```

| Crate | Owns | Depends on a parser? |
|---|---|---|
| `sqlang-core` | Query lexer / parser, evaluator, field selection, file walk (`ignore` + `globset`), parallel scan (`rayon`), file metadata, `Language` trait, `Registry` | No |
| `sqlang-lang-js` | JS / TS / JSX / TSX → rows, via [oxc](https://oxc.rs) | oxc |
| `sqlang-cli` | `sqlang` binary: CLI and `sqlang mcp` | No |

## Query pipeline

1. `parse` turns the query string into a `Query`.
2. The walker lists files under `cwd` that match `FROM` and respect `.gitignore`.
3. Files are scanned in parallel. Each file goes to the backend that owns its extension, which returns `CodeNode`s.
4. The core attaches `meta`, filters by entity kind and `WHERE`.
5. `ORDER BY`, then `LIMIT`. Without `ORDER BY`, files are processed in batches of 256 so `LIMIT` stops early.
6. `Output::projected()` applies the field list.

Backends only map their AST to `CodeNode`. Filtering, metadata, ordering and output are shared.

## Adding a language

Example: Python with a hypothetical `my_python_parser` crate.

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
use sqlang_core::{CodeNode, Language, LineIndex, NodeKind, Value};

pub struct Python;

impl Language for Python {
    fn id(&self) -> &'static str { "py" }
    fn extensions(&self) -> &'static [&'static str] { &["py", "pyi"] }

    fn extract(&self, path: &Path, source: &str) -> Result<Vec<CodeNode>, String> {
        let ast = my_python_parser::parse(source).map_err(|e| e.to_string())?;
        let lines = LineIndex::new(source);
        let mut out = Vec::new();
        for def in ast.function_defs() {
            let (line, column) = lines.position(def.start);
            let (end_line, end_column) = lines.position(def.end);
            out.push(CodeNode {
                kind: NodeKind::Function,
                lang: "py",
                name: def.name.clone(),
                args: def.params.iter().map(|p| Value::from(p.as_str())).collect(),
                text: source[def.start..def.end].to_owned(),
                file: path.to_path_buf(),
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

- **Map to the shared kinds.** Use `Call`, `Function`, `Class`, `Variable`, picking the closest kind (Python `def` → `Function`, Rust `fn` → `Function`, Go method → `Function`). This keeps queries portable across languages.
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

- Put fixtures in `examples/py/`.
- Add `crates/sqlang-cli/tests/lang_py.rs` using `tests/common` helpers. Cover each kind, `args` conventions, positions on a multi-line node, and a file with a syntax error (must become a warning).
- Run `cargo test && cargo clippy --all-targets`.

## Candidate parsers

| Language | Crate |
|---|---|
| Python | `ruff_python_parser` |
| Rust | `syn` (full) or `ra_ap_syntax` |
| Go, Java, C#, others | `tree-sitter` + grammar crate |
| CSS | `lightningcss` |
