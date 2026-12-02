//! `--cache` flags on the real binary.

use std::path::PathBuf;
use std::process::Command;

fn workdir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sqlang-cli-cache-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.test.ts"), "test('one', 42, true, null, () => {});\ntest('two', () => {});\n").unwrap();
    dir
}

/// Returns (stdout, stderr).
fn sqlang(dir: &PathBuf, args: &[&str]) -> (String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_sqlang")).args(args).current_dir(dir).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    (String::from_utf8(out.stdout).unwrap(), String::from_utf8(out.stderr).unwrap())
}

const Q: &str = "SELECT call AS c (name, args) FROM '*.ts' WHERE c.name = 'test'";

#[test]
fn cache_flag_writes_file_and_warm_run_hits() {
    let dir = workdir("basic");
    let (cold, err) = sqlang(&dir, &["--cache", "--stats", "--json", Q]);
    assert!(err.contains("0 hits, 1 misses"), "{err}");
    assert!(dir.join(".sqlangcache").exists());

    let (warm, err) = sqlang(&dir, &["--cache", "--stats", "--json", Q]);
    assert!(err.contains("1 hits, 0 misses"), "{err}");
    assert_eq!(cold, warm);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn custom_location_and_content_strategy() {
    let dir = workdir("loc");
    let (_, err) = sqlang(&dir, &["--cache-location", "c/x.bin", "--cache-strategy", "content", "--stats", Q]);
    assert!(err.contains("1 misses"), "{err}");
    assert!(!err.contains("not saved"), "{err}");
    assert!(dir.join("c/x.bin").exists(), "missing parent dir is created");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn no_cache_flag_writes_nothing() {
    let dir = workdir("none");
    sqlang(&dir, &[Q]);
    assert!(!dir.join(".sqlangcache").exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn bad_flags_are_reported() {
    let dir = workdir("bad");
    let out = Command::new(env!("CARGO_BIN_EXE_sqlang"))
        .args(["--cache-strategy", "nope", Q])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("unknown cache strategy 'nope'"));
    std::fs::remove_dir_all(dir).unwrap();
}
