use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use sqlang_core::{Options, Registry, Value, execute, parse_statement, plan};
use sqlang_lang_rust::Rust;

struct Project(PathBuf);

impl Project {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "sqlang-rust-integration-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn query_and_dry_run_rename_rust_function() {
    let p = Project::new();
    let source = "pub fn old(x: i32) -> i32 { x + 1 }\nfn main() { old(1); }\n";
    let file = p.0.join("lib.rs");
    std::fs::write(&file, source).unwrap();
    let registry = Registry::new().register(Rust);
    let rows = execute(
        "SELECT function AS f (name, path) FROM '*.rs' WHERE f.name = 'old'",
        &registry,
        &p.0,
    )
    .unwrap()
    .projected();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].get(&Value::from("name")), Value::from("old"));

    let statement = parse_statement(
        "UPDATE function AS f FROM '*.rs' SET f.name = 'fresh' WHERE f.name = 'old'",
    )
    .unwrap();
    let plan = plan(&statement, &registry, &Options::new(&p.0)).unwrap();
    assert!(plan.diff().contains("pub fn fresh"));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), source);
    plan.apply().unwrap();
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("pub fn fresh")
    );
}

#[test]
fn invalid_rust_mutation_is_refused_without_writing() {
    let p = Project::new();
    let source = "fn old() {}\n";
    let file = p.0.join("lib.rs");
    std::fs::write(&file, source).unwrap();
    let statement = parse_statement(
        "UPDATE function AS f FROM '*.rs' SET f.text = 'fn broken(' WHERE f.name = 'old'",
    )
    .unwrap();
    assert!(
        plan(
            &statement,
            &Registry::new().register(Rust),
            &Options::new(&p.0)
        )
        .is_err()
    );
    assert_eq!(std::fs::read_to_string(file).unwrap(), source);
}
