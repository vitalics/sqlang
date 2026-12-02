use std::path::PathBuf;

use sqlang_core::{Output, Registry, Value, execute};
use sqlang_lang_js::JavaScript;

pub fn examples() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples")
}

/// Run a query against `examples/` with the JS backend; fails on warnings.
pub fn run(q: &str) -> Output {
    let out = execute(q, &Registry::new().register(JavaScript), &examples()).unwrap();
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    out
}

/// Projected rows, as an agent / `--json` would see them.
#[allow(dead_code)]
pub fn rows(q: &str) -> Vec<Value> {
    run(q).projected()
}

#[allow(dead_code)]
pub fn field(row: &Value, path: &str) -> Value {
    path.split('.')
        .fold(row.clone(), |v, k| v.get(&Value::from(k)))
}
