//! Python imports participate in source navigation like JS and Rust imports.

use std::path::Path;

use sqlang_core::Language;
use sqlang_lang_py::Python;

#[test]
fn imported_bindings_are_queryable() {
    let source = "import os.path as path\nfrom service.api import fetch as load, cache\n";
    let rows = Python.extract(Path::new("app.py"), source).unwrap();
    let names: Vec<_> = rows
        .iter()
        .filter(|row| row.kind == "import")
        .map(|row| row.name.as_str())
        .collect();
    assert_eq!(names, ["os.path", "fetch", "cache"]);
}
