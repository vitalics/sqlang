//! Optional smoke test against a real C# monorepo. The ordinary suite stays hermetic.
//!
//! SQLANG_CSHARP_REPO=/path/to/csharp-repo \
//!   cargo test -p sqlang-lang-csharp --test real_repo -- --ignored --nocapture

use std::path::Path;
use std::time::Instant;

use sqlang_core::{Registry, execute};
use sqlang_lang_csharp::CSharp;

#[test]
#[ignore = "requires SQLANG_CSHARP_REPO pointing at a local C# repository"]
fn scans_real_csharp_project() {
    let root = std::env::var("SQLANG_CSHARP_REPO").expect("set SQLANG_CSHARP_REPO");
    let root = Path::new(&root);
    assert!(root.is_dir());
    let registry = Registry::new().register(CSharp);
    for (label, query) in [
        (
            "classes",
            "SELECT class AS c (path, name) FROM 'src/**/*.cs'",
        ),
        (
            "records",
            "SELECT record AS r (path, name) FROM 'src/**/*.cs' LIMIT 1",
        ),
        (
            "test methods",
            "SELECT method AS m (path, name) FROM 'tests/**/*.cs' WHERE m.extra.test LIMIT 1",
        ),
        (
            "generic calls",
            "SELECT call AS c (path, name) FROM 'tests/**/*.cs' WHERE c.name LIKE '%<%' LIMIT 1",
        ),
    ] {
        let start = Instant::now();
        let output = execute(query, &registry, root).unwrap();
        assert!(output.warnings.is_empty(), "{label}: {:?}", output.warnings);
        assert!(
            !output.rows.is_empty(),
            "{label}: no rows in {}",
            root.display()
        );
        assert!(output.rows.iter().all(|row| row.file.starts_with(root)));
        println!(
            "{label}: {} rows in {:.2?}",
            output.rows.len(),
            start.elapsed()
        );
    }
}
