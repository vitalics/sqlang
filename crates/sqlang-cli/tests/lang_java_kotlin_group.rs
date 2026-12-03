use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "sqlang-jvm-group-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        std::fs::write(
            path.join("A.java"),
            "class A { void run() { hit(); hit(); } }\n",
        )
        .unwrap();
        std::fs::write(path.join("B.kt"), "class B { fun run() { hit() } }\n").unwrap();
        Self(path)
    }

    fn run(&self, args: &[&str]) -> String {
        let out = Command::new(env!("CARGO_BIN_EXE_sqlang"))
            .current_dir(&self.0)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn mixed_java_kotlin_grouping_order_and_explain_analyze() {
    let dir = Dir::new();
    let query = "SELECT call AS c (lang, count(*) AS n) FROM '*.java', '*.kt' WHERE c.name = 'hit' GROUP BY c.lang ORDER BY n DESC";
    let json = dir.run(&["--json", query]);
    let rows: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(
        rows,
        serde_json::json!([{"lang":"java","n":2},{"lang":"kotlin","n":1}])
    );

    let plan = dir.run(&[&format!("EXPLAIN {query}")]);
    assert!(plan.contains("group by:  c.lang"), "{plan}");
    assert!(plan.contains("count(*) AS n"), "{plan}");
    assert!(!plan.contains("actual:"), "{plan}");

    let analyze = dir.run(&[&format!("EXPLAIN ANALYZE {query}")]);
    assert!(analyze.contains("→ 2 returned"), "{analyze}");
    assert!(analyze.contains("actual:"), "{analyze}");
}
