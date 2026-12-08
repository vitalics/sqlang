use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "sqlang-cli-modes-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        std::fs::write(
            path.join("a.ts"),
            "export function found() {}\nfound();\nghost();\n",
        )
        .unwrap();
        Self(path)
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_sqlang"))
            .current_dir(&self.0)
            .args(args)
            .output()
            .unwrap()
    }

    fn source(&self) -> String {
        std::fs::read_to_string(self.0.join("a.ts")).unwrap()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn stdout(out: &Output) -> String {
    String::from_utf8(out.stdout.clone()).unwrap()
}

fn stderr(out: &Output) -> String {
    String::from_utf8(out.stderr.clone()).unwrap()
}

#[test]
fn select_modes_and_cache_stats() {
    let d = Dir::new();
    let sql = "SELECT function AS f (name) FROM '*.ts' WHERE f.name = 'found'";
    let plain = d.run(&[sql]);
    assert!(plain.status.success(), "{}", stderr(&plain));
    assert!(stdout(&plain).contains("[function] found"));

    let json = d.run(&["--json", sql]);
    assert!(json.status.success());
    let parsed: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(parsed[0]["name"], "found");

    let compact = d.run(&["--compact", "--json", sql]);
    assert!(compact.status.success());
    assert!(stdout(&compact).contains("found"));
    assert!(!stdout(&compact).contains("\"name\""));

    let cache_path = d.0.join("rows.cache");
    let cache = cache_path.to_str().unwrap();
    let first = d.run(&["--cache-location", cache, "--stats", sql]);
    assert!(first.status.success(), "{}", stderr(&first));
    assert!(stderr(&first).contains("cache: 0 hits, 1 misses"));
    let second = d.run(&["--cache-location", cache, "--stats", sql]);
    assert!(second.status.success(), "{}", stderr(&second));
    assert!(stderr(&second).contains("cache: 1 hits, 0 misses"));
}

#[test]
fn invalid_arguments_and_queries_fail_with_useful_errors() {
    let d = Dir::new();
    for (args, expected) in [
        (vec!["--unknown"], "unknown flag --unknown"),
        (vec![], "Usage: sqlang"),
        (vec!["--cache-location"], "--cache-location needs a path"),
        (vec!["SELECT"], "expected"),
    ] {
        let out = d.run(&args);
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert!(
            stderr(&out).contains(expected),
            "{args:?}: {}",
            stderr(&out)
        );
    }
}

#[test]
fn help_command_and_flags_print_usage_without_side_effects() {
    let d = Dir::new();
    let original = d.source();
    for args in [
        vec!["help"],
        vec!["--help"],
        vec!["-h"],
        vec!["--json", "--help"],
        vec!["index", "--help"],
        vec!["mcp", "--help"],
    ] {
        let out = d.run(&args);
        assert_eq!(out.status.code(), Some(0), "{args:?}: {}", stderr(&out));
        assert_eq!(stderr(&out), "", "{args:?}");
        let help = stdout(&out);
        assert!(help.starts_with("Usage: sqlang "), "{args:?}: {help}");
        assert!(help.contains("--help"), "{args:?}: {help}");
        assert!(help.contains("Languages: js, py, rust, go, csharp, java, kotlin, cpp, c, docker"), "{args:?}: {help}");
        assert_eq!(d.source(), original);
        assert!(!d.0.join(".sqlangindex").exists(), "{args:?}");
        assert!(!d.0.join(".sqlangcache").exists(), "{args:?}");
    }
}

#[test]
fn write_is_dry_run_until_flag_and_json_reports_apply() {
    let d = Dir::new();
    let sql = "UPDATE function AS f FROM '*.ts' SET f.name = 'renamed' WHERE f.name = 'found'";
    let before = d.source();
    let dry = d.run(&[sql]);
    assert!(dry.status.success(), "{}", stderr(&dry));
    assert!(stdout(&dry).contains("+export function renamed() {}"));
    assert!(stderr(&dry).contains("dry run:"));
    assert_eq!(d.source(), before);

    let applied = d.run(&["--write", "--json", sql]);
    assert!(applied.status.success(), "{}", stderr(&applied));
    let body: serde_json::Value = serde_json::from_slice(&applied.stdout).unwrap();
    assert_eq!(body["applied"], true);
    assert_eq!(body["edits"], 1);
    assert!(stderr(&applied).contains("applied 1 edit(s)"));
    assert!(d.source().contains("function renamed()"));
}

#[test]
fn join_text_marks_rows_and_null_aliases() {
    let d = Dir::new();
    let sql = "SELECT call AS c FROM '*.ts' LEFT JOIN function AS f IN '*.ts' ON c.name = f.name";
    let out = d.run(&[sql]);
    assert!(out.status.success(), "{}", stderr(&out));
    let text = stdout(&out);
    assert!(text.contains("// ── row 1"), "{text}");
    assert!(text.contains("// f: NULL"), "{text}");
    assert!(text.contains("// c: a.ts:"), "{text}");
}
