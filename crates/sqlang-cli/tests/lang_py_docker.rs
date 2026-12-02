use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

fn fixture() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join(format!(
        "sqlang-multilang-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("app.py"), "def greet(name):\n    print(name)\n\nclass Service:\n    def run(self):\n        return greet('world')\n").unwrap();
    std::fs::write(
        dir.join("Dockerfile"),
        "FROM python:3.12 AS build\nCOPY app.py /app/\nRUN python /app/app.py\n",
    )
    .unwrap();
    dir
}

fn query(dir: &PathBuf, sql: &str) -> Vec<serde_json::Value> {
    let out = Command::new(env!("CARGO_BIN_EXE_sqlang"))
        .args(["--json", sql])
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

#[test]
fn cli_queries_python_and_extensionless_dockerfile() {
    let dir = fixture();
    let functions = query(
        &dir,
        "SELECT function AS f (name, kind, lang, path) FROM '*.py'",
    );
    assert_eq!(functions.len(), 2);
    assert_eq!(functions[0]["name"], "greet");
    assert_eq!(functions[1]["kind"], "method");
    assert_eq!(functions[0]["lang"], "py");
    let stages = query(
        &dir,
        "SELECT stage AS s (name, path, lang) FROM 'Dockerfile*'",
    );
    assert_eq!(stages.len(), 1);
    assert_eq!(stages[0]["name"], "build");
    assert_eq!(stages[0]["path"], "Dockerfile");
    let calls = query(
        &dir,
        "SELECT call AS c (lang, name) FROM '*.py', 'Dockerfile*' WHERE c.name = 'RUN' OR c.name = 'greet'",
    );
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0]["lang"], "docker");
    assert_eq!(calls[1]["lang"], "py");
    let rename = Command::new(env!("CARGO_BIN_EXE_sqlang"))
        .arg("UPDATE function AS f FROM '*.py' SET f.name = 'hello' WHERE f.name = 'greet'")
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(
        rename.status.success(),
        "{}",
        String::from_utf8_lossy(&rename.stderr)
    );
    assert!(String::from_utf8_lossy(&rename.stdout).contains("def hello(name):"));
    assert!(
        std::fs::read_to_string(dir.join("app.py"))
            .unwrap()
            .contains("def greet(name):"),
        "dry run must not write"
    );
    let write = Command::new(env!("CARGO_BIN_EXE_sqlang"))
        .arg("INSERT INTO 'Dockerfile' AT END VALUES ('RUN echo unsafe')")
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(!write.status.success());
    assert!(
        String::from_utf8_lossy(&write.stderr)
            .contains("write statements are not supported for docker")
    );
    std::fs::remove_dir_all(dir).unwrap();
}
