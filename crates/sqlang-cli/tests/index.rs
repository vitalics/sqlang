//! Name index: build / save / load, which files a query skips unread, and
//! that results never depend on the index being fresh.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use sqlang_core::{NameIndex, Options, Registry, ScanStats, execute_with};

struct Dir(PathBuf);

impl Dir {
    fn new(files: &[(&str, &str)]) -> Dir {
        static N: AtomicU64 = AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!(
            "sqlang-index-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&p).unwrap();
        let d = Dir(p);
        for (f, s) in files {
            d.write(f, s);
        }
        d
    }

    fn write(&self, f: &str, s: &str) {
        let p = self.0.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, s).unwrap();
    }

    /// Make the next write visible to mtime-based checks even on coarse clocks.
    fn touch_later(&self, f: &str) {
        let later = SystemTime::now() + Duration::from_secs(10);
        std::fs::File::options()
            .write(true)
            .open(self.0.join(f))
            .unwrap()
            .set_modified(later)
            .unwrap();
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn reg() -> Registry {
    Registry::new()
        .register(sqlang_lang_js::JavaScript)
        .register(sqlang_lang_py::Python)
}

/// (row names, files skipped by the index, files parsed)
fn run(d: &Dir, ix: &NameIndex, sql: &str) -> (Vec<String>, usize, usize) {
    let stats = ScanStats::default();
    let mut o = Options::new(&d.0).index(ix);
    o.stats = Some(&stats);
    let out = execute_with(sql, &reg(), &o).unwrap();
    let mut names: Vec<String> = out.rows.iter().map(|r| r.name.clone()).collect();
    names.sort();
    let n = |a: &std::sync::atomic::AtomicUsize| a.load(Ordering::Relaxed);
    (names, n(&stats.files_index_skipped), n(&stats.files_parsed))
}

const FILES: &[(&str, &str)] = &[
    ("a.ts", "export function alpha() {}\n"),
    ("b.ts", "export function beta() { obj.load(1); }\n"),
    ("c.ts", "export function gamma() {}\n"),
    ("s.py", "def alpha():\n    pass\n"),
];

#[test]
fn name_query_reads_only_candidate_files() {
    let d = Dir::new(FILES);
    let (ix, st) = NameIndex::build(&d.0, &reg());
    assert_eq!((st.files, st.failed), (4, 0));
    let (rows, skipped, parsed) = run(
        &d,
        &ix,
        "SELECT function AS f FROM '*' WHERE f.name = 'alpha'",
    );
    assert_eq!(rows, ["alpha", "alpha"]);
    assert_eq!((skipped, parsed), (2, 2), "b.ts and c.ts are not read");
}

#[test]
fn in_lists_and_method_needles_use_the_index() {
    let d = Dir::new(FILES);
    let (ix, _) = NameIndex::build(&d.0, &reg());
    let (rows, skipped, _) = run(
        &d,
        &ix,
        "SELECT function AS f FROM '*.ts' WHERE f.name IN ('beta', 'gamma')",
    );
    assert_eq!(
        (rows, skipped),
        (vec!["beta".to_owned(), "gamma".to_owned()], 1)
    );
    let (rows, skipped, parsed) = run(
        &d,
        &ix,
        "SELECT call AS c FROM '*.ts' WHERE c.extra.method = 'load'",
    );
    assert_eq!((rows, skipped, parsed), (vec!["obj.load".to_owned()], 2, 1));
}

#[test]
fn queries_without_a_name_equality_ignore_the_index() {
    let d = Dir::new(FILES);
    let (ix, _) = NameIndex::build(&d.0, &reg());
    let (rows, skipped, parsed) = run(
        &d,
        &ix,
        "SELECT function AS f FROM '*.ts' WHERE f.name LIKE '%a'",
    );
    assert_eq!((rows.len(), skipped, parsed), (3, 0, 3));
}

#[test]
fn changed_and_new_files_are_scanned_even_with_a_stale_index() {
    let d = Dir::new(FILES);
    let (ix, _) = NameIndex::build(&d.0, &reg());
    d.write(
        "c.ts",
        "export function gamma() {}\nexport function delta() {}\n",
    );
    d.touch_later("c.ts");
    d.write("new.ts", "export function delta() {}\n");
    let (rows, _, _) = run(
        &d,
        &ix,
        "SELECT function AS f FROM '*.ts' WHERE f.name = 'delta'",
    );
    assert_eq!(rows, ["delta", "delta"], "stale index must not hide rows");
}

#[test]
fn save_load_roundtrip_and_bad_files() {
    let d = Dir::new(FILES);
    let (ix, st) = NameIndex::build(&d.0, &reg());
    let path = d.0.join(".sqlangindex");
    ix.save(&path).unwrap();
    let back = NameIndex::load(&path).unwrap();
    assert_eq!(back.len(), st.files);
    let (rows, skipped, _) = run(
        &d,
        &back,
        "SELECT function AS f FROM '*.ts' WHERE f.name = 'gamma'",
    );
    assert_eq!((rows, skipped), (vec!["gamma".to_owned()], 2));

    let missing = NameIndex::load(&d.0.join("nope")).unwrap_err();
    assert!(missing.contains("sqlang index"), "{missing}");
    std::fs::write(d.0.join("junk"), b"\xff\xff\xff").unwrap();
    let junk = NameIndex::load(&d.0.join("junk")).unwrap_err();
    assert!(junk.contains("not a sqlang index"), "{junk}");
    assert!(NameIndex::default().is_empty());
}

#[test]
fn unparsable_files_are_left_out_and_scanned_normally() {
    // bad.py mentions `ok`, so the substring prefilter cannot skip it either.
    let d = Dir::new(&[
        ("ok.ts", "export function ok() {}\n"),
        ("bad.py", "def ok(:\n"),
    ]);
    let (ix, st) = NameIndex::build(&d.0, &reg());
    assert_eq!((st.files, st.failed), (1, 1));
    let stats = ScanStats::default();
    let mut o = Options::new(&d.0).index(&ix);
    o.stats = Some(&stats);
    let out = execute_with(
        "SELECT function AS f FROM '*' WHERE f.name = 'ok'",
        &reg(),
        &o,
    )
    .unwrap();
    assert_eq!(out.rows.len(), 1);
    assert_eq!(
        out.warnings.len(),
        1,
        "bad.py is still scanned and reported"
    );
}

fn sqlang(dir: &Path, args: &[&str]) -> (bool, String, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_sqlang"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    (
        o.status.success(),
        String::from_utf8(o.stdout).unwrap(),
        String::from_utf8(o.stderr).unwrap(),
    )
}

#[test]
fn cli_index_build_query_and_explain() {
    let d = Dir::new(FILES);
    let (ok, _, err) = sqlang(&d.0, &["index"]);
    assert!(ok && err.contains("indexed 4 files"), "{err}");
    assert!(d.0.join(".sqlangindex").exists());
    let (ok, out, _) = sqlang(
        &d.0,
        &[
            "--index",
            "--compact",
            "SELECT function AS f (name) FROM '*.ts' WHERE f.name = 'beta'",
        ],
    );
    assert!(ok && out.contains("beta"), "{out}");
    let (ok, out, _) = sqlang(
        &d.0,
        &[
            "--index",
            "EXPLAIN ANALYZE SELECT function AS f FROM '*.ts' WHERE f.name = 'beta'",
        ],
    );
    assert!(
        ok && out.contains("index:     4 files indexed;")
            && out.contains("2 skipped by index (not read)"),
        "{out}"
    );
    let (ok, out, _) = sqlang(
        &d.0,
        &[
            "--index",
            "EXPLAIN SELECT function AS f FROM '*.ts' WHERE f.name LIKE 'b%'",
        ],
    );
    assert!(ok && out.contains("not used: no name"), "{out}");

    let (ok, _, err) = sqlang(&d.0, &["index", "--index-location", "idx/names.bin"]);
    assert!(
        ok && err.contains("idx/names.bin"),
        "parent dir must not be required: {err}"
    );
    let (ok, _, err) = sqlang(
        &d.0,
        &["--index-location", "missing.bin", "SELECT call FROM '*.ts'"],
    );
    assert!(!ok && err.contains("sqlang index"), "{err}");
    let (ok, _, err) = sqlang(&d.0, &["--index-location"]);
    assert!(
        !ok && err.contains("--index-location needs a path"),
        "{err}"
    );
}

#[test]
fn mcp_uses_the_index_and_reports_a_missing_one() {
    use std::io::Write;
    let d = Dir::new(FILES);
    sqlang(&d.0, &["index"]);
    let req = |sql: &str| {
        serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"query","arguments":{"sql":sql}}})
            .to_string()
    };
    let talk = |args: &[&str], lines: &[String]| -> Vec<serde_json::Value> {
        let mut c = Command::new(env!("CARGO_BIN_EXE_sqlang"))
            .arg("mcp")
            .args(args)
            .current_dir(&d.0)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        c.stdin
            .take()
            .unwrap()
            .write_all((lines.join("\n") + "\n").as_bytes())
            .unwrap();
        String::from_utf8(c.wait_with_output().unwrap().stdout)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    };
    let r = talk(
        &["--index"],
        &[req(
            "EXPLAIN ANALYZE SELECT function AS f FROM '*.ts' WHERE f.name = 'alpha'",
        )],
    );
    let text = r[0]["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("2 skipped by index"), "{text}");
    let r = talk(
        &["--index-location", "gone.bin"],
        &[req("SELECT call FROM '*.ts'")],
    );
    assert_eq!(r[0]["result"]["isError"], true);
}

#[test]
fn changed_new_and_deleted_files_are_merged_after_queries() {
    let d = Dir::new(FILES);
    let (ix, _) = NameIndex::build(&d.0, &reg());
    let path = d.0.join(".sqlangindex");
    ix.save(&path).unwrap();
    d.write("c.ts", "export function delta() {}\n");
    d.touch_later("c.ts");
    d.write("new.ts", "export function delta() {}\n");
    std::fs::remove_file(d.0.join("b.ts")).unwrap();
    let (found, _, _) = run(
        &d,
        &ix,
        "SELECT function AS f FROM '*.ts' WHERE f.name = 'delta'",
    );
    assert_eq!(found, ["delta", "delta"]);
    assert_eq!(ix.pending(), 2);
    assert_eq!(ix.save_updates(&path, &d.0).unwrap(), 2);
    let fresh = NameIndex::load(&path).unwrap();
    assert_eq!(fresh.len(), 4, "deleted b.ts must leave the index");
    let (found, _, parsed) = run(
        &d,
        &fresh,
        "SELECT function AS f FROM '*.ts' WHERE f.name = 'beta'",
    );
    assert!(found.is_empty());
    assert_eq!(parsed, 0, "all remaining files are indexed and irrelevant");
    let (found, _, parsed) = run(
        &d,
        &fresh,
        "SELECT function AS f FROM '*.ts' WHERE f.name = 'delta'",
    );
    assert_eq!(found, ["delta", "delta"]);
    assert_eq!(parsed, 2);
    let before = std::fs::metadata(&path).unwrap().modified().unwrap();
    assert_eq!(ix.save_updates(&path, &d.0).unwrap(), 0);
    assert_eq!(
        std::fs::metadata(&path).unwrap().modified().unwrap(),
        before
    );
}

#[test]
fn latest_reparse_of_one_file_wins_before_save() {
    let d = Dir::new(&[("a.ts", "export function before() {}\n")]);
    let (ix, _) = NameIndex::build(&d.0, &reg());
    let path = d.0.join(".sqlangindex");
    ix.save(&path).unwrap();
    d.write("a.ts", "export function middle() {}\n");
    d.touch_later("a.ts");
    assert_eq!(
        run(
            &d,
            &ix,
            "SELECT function AS f FROM '*.ts' WHERE f.name = 'middle'"
        )
        .0,
        ["middle"]
    );
    d.write("a.ts", "export function latest() {}\n");
    d.touch_later("a.ts");
    assert_eq!(
        run(
            &d,
            &ix,
            "SELECT function AS f FROM '*.ts' WHERE f.name = 'latest'"
        )
        .0,
        ["latest"]
    );
    assert_eq!(ix.pending(), 2);
    assert_eq!(ix.save_updates(&path, &d.0).unwrap(), 1);
    let fresh = NameIndex::load(&path).unwrap();
    assert_eq!(
        run(
            &d,
            &fresh,
            "SELECT function AS f FROM '*.ts' WHERE f.name = 'middle'"
        )
        .2,
        0
    );
    assert_eq!(
        run(
            &d,
            &fresh,
            "SELECT function AS f FROM '*.ts' WHERE f.name = 'latest'"
        )
        .0,
        ["latest"]
    );
}

#[test]
fn mcp_index_is_saved_after_query() {
    use std::io::Write;
    let d = Dir::new(&[("a.ts", "export function before() {}\n")]);
    let (ok, _, err) = sqlang(&d.0, &["index"]);
    assert!(ok, "{err}");
    d.write("a.ts", "export function after() {}\n");
    d.touch_later("a.ts");
    d.write("new.ts", "export function after() {}\n");
    let request = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"query","arguments":{"sql":"SELECT function AS f FROM '*.ts' WHERE f.name = 'after'"}}});
    let mut child = Command::new(env!("CARGO_BIN_EXE_sqlang"))
        .args(["mcp", "--index"])
        .current_dir(&d.0)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(format!("{request}\n").as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let response: serde_json::Value =
        serde_json::from_slice(output.stdout.split(|b| *b == b'\n').next().unwrap()).unwrap();
    assert_eq!(response["result"]["isError"], false);
    let fresh = NameIndex::load(&d.0.join(".sqlangindex")).unwrap();
    assert_eq!(fresh.len(), 2);
    let (rows, _, parsed) = run(
        &d,
        &fresh,
        "SELECT function AS f FROM '*.ts' WHERE f.name = 'before'",
    );
    assert!(rows.is_empty());
    assert_eq!(parsed, 0, "MCP must persist fresh entries");
}
