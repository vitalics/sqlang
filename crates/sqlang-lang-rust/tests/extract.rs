use std::path::Path;

use sqlang_core::Language;
use sqlang_lang_rust::Rust;

const SOURCE: &str = "\
use crate::service::{fetch as load, cache};
pub use crate::api::Client;

pub struct Store;

impl Store {
    pub fn run(&self) {
        let callback = |id| fetch(id);
        callback(1);
    }
}
";

#[test]
fn nested_definitions_calls_and_imports_are_extracted() {
    let rows = Rust.extract(Path::new("lib.rs"), SOURCE).unwrap();
    let has = |kind: &str, name: &str| rows.iter().any(|r| r.kind == kind && r.name == name);
    assert!(has("struct", "Store"));
    assert!(has("impl", "Store"));
    assert!(has("method", "run"));
    assert!(has("call", "fetch"));
    assert!(has("call", "callback"));
    assert!(has("import", "fetch"));
    assert!(has("import", "cache"));
    assert!(has("export", "Client"));
    assert!(rows.iter().any(|r| r.kind == "closure"));
}

#[test]
fn spans_and_positions_point_to_original_source() {
    let rows = Rust.extract(Path::new("lib.rs"), SOURCE).unwrap();
    let call = rows
        .iter()
        .find(|r| r.kind == "call" && r.name == "fetch")
        .unwrap();
    assert_eq!(&SOURCE[call.start..call.end], "fetch(id)");
    assert_eq!(call.line, 8);
    assert_eq!(call.text, "fetch(id)");
    let spans = Rust.extract_spans(Path::new("lib.rs"), SOURCE).unwrap();
    assert_eq!(spans.len(), rows.len());
    assert!(spans.iter().all(|r| r.text.is_empty()));
}

#[test]
fn invalid_rust_is_rejected_for_writes() {
    assert!(Rust.check(Path::new("lib.rs"), "fn broken( {").is_err());
}
