//! `--scip` through the real binary: CLI query / RENAME, MCP with index reload,
//! and the CLI / MCP branches around them (warnings, errors, cwd).

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use protobuf::{EnumOrUnknown, Message};
use scip::types::{Document, Index, Occurrence, PositionEncoding, SymbolRole};
use serde_json::{Value as Json, json};

const API: &str = "export function getUser(id) { return id; }\n";
const APP: &str = "import { getUser } from './api';\ngetUser(1);\n";

fn write_index(path: &Path, symbol: &str) {
    let occ = |r: &[i32], def: bool| {
        let mut o = Occurrence::new();
        o.range = r.to_vec();
        o.symbol = symbol.into();
        o.symbol_roles = if def { SymbolRole::Definition as i32 } else { 0 };
        o
    };
    let doc = |p: &str, occs| {
        let mut d = Document::new();
        d.relative_path = p.into();
        d.position_encoding = EnumOrUnknown::new(PositionEncoding::UTF8CodeUnitOffsetFromLineStart);
        d.occurrences = occs;
        d
    };
    let mut ix = Index::new();
    ix.documents = vec![doc("api.ts", vec![occ(&[0, 16, 23], true)]), doc("app.ts", vec![occ(&[0, 9, 16], false), occ(&[1, 0, 7], false)])];
    std::fs::write(path, ix.write_to_bytes().unwrap()).unwrap();
}

struct Dir(PathBuf);

impl Dir {
    fn new() -> Dir {
        static N: AtomicU64 = AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!("sqlang-scip-cli-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(p.join("api.ts"), API).unwrap();
        std::fs::write(p.join("app.ts"), APP).unwrap();
        write_index(&p.join("index.scip"), "S1");
        Dir(p)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn sqlang(dir: &Path, args: &[&str]) -> (bool, String, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_sqlang")).args(args).current_dir(dir).output().unwrap();
    (o.status.success(), String::from_utf8(o.stdout).unwrap(), String::from_utf8(o.stderr).unwrap())
}

#[test]
fn cli_query_shows_symbols_and_rename_writes() {
    let d = Dir::new();
    let (ok, out, _) = sqlang(&d.0, &["--scip", "index.scip", "--compact", "SELECT call AS c (name, extra.symbol) FROM 'app.ts'"]);
    assert!(ok && out.contains("S1\tgetUser"), "{out}");
    let (ok, out, err) = sqlang(&d.0, &["--scip", "index.scip", "RENAME SYMBOL 'S1' TO 'fetchUser'"]);
    assert!(ok && !out.contains("+getUser") && out.contains("+fetchUser(1);") && err.contains("dry run: 3 edit(s)"), "{out}{err}");
    let (ok, _, err) = sqlang(&d.0, &["--scip", "index.scip", "--write", "RENAME SYMBOL 'S1' TO 'fetchUser'"]);
    assert!(ok && err.contains("applied 3 edit(s)"), "{err}");
    assert_eq!(std::fs::read_to_string(d.0.join("app.ts")).unwrap(), "import { fetchUser } from './api';\nfetchUser(1);\n");
}

#[test]
fn cli_scip_errors() {
    let d = Dir::new();
    let (ok, _, err) = sqlang(&d.0, &["--scip", "missing.scip", "SELECT call FROM '*.ts'"]);
    assert!(!ok && err.contains("missing.scip"), "{err}");
    let (ok, _, err) = sqlang(&d.0, &["--scip"]);
    assert!(!ok && err.contains("--scip needs a path"), "{err}");
    std::fs::write(d.0.join("junk.scip"), b"\xff\xff junk").unwrap();
    let (ok, _, err) = sqlang(&d.0, &["--scip", "junk.scip", "SELECT call FROM '*.ts'"]);
    assert!(!ok && err.contains("not a SCIP index"), "{err}");
}

#[test]
fn cli_query_error_warning_and_empty_result() {
    let d = Dir::new();
    let (ok, _, err) = sqlang(&d.0, &["SELECT call AS c FROM '*.ts' WHERE nope.name = 'x'"]);
    assert!(!ok && err.contains("unknown identifier 'nope'"), "{err}");
    std::fs::write(d.0.join("broken.js"), "function (").unwrap();
    let (ok, _, err) = sqlang(&d.0, &["SELECT call AS c FROM '*.js'"]);
    assert!(ok && err.contains("warning: broken.js") && err.contains("0 rows"), "{err}");
}

#[test]
fn cli_write_plan_warning_for_already_broken_file() {
    let d = Dir::new();
    std::fs::write(d.0.join("b.ts"), "foo();\nconst x;\n").unwrap();
    let (ok, _, err) = sqlang(&d.0, &["UPDATE call AS c FROM 'b.ts' SET c.name = 'bar'"]);
    assert!(ok && err.contains("warning: b.ts: file had syntax errors before"), "{err}");
}

/// Long-lived MCP session: send one request, read one response.
struct Mcp(std::process::Child, BufReader<std::process::ChildStdout>);

impl Mcp {
    fn start(dir: &Path, args: &[&str]) -> Mcp {
        let mut c = Command::new(env!("CARGO_BIN_EXE_sqlang"))
            .arg("mcp")
            .args(args)
            .current_dir(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let out = BufReader::new(c.stdout.take().unwrap());
        Mcp(c, out)
    }

    fn call(&mut self, tool: &str, args: Json) -> Json {
        let req = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":args}});
        let stdin = self.0.stdin.as_mut().unwrap();
        // A blank line first: the server must skip it.
        writeln!(stdin, "\n{req}").unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        self.1.read_line(&mut line).unwrap();
        serde_json::from_str::<Json>(&line).unwrap()["result"].clone()
    }

    fn text(&mut self, tool: &str, args: Json) -> String {
        self.call(tool, args)["content"][0]["text"].as_str().unwrap().to_owned()
    }
}

impl Drop for Mcp {
    fn drop(&mut self) {
        let _ = self.0.kill();
    }
}

#[test]
fn mcp_reloads_index_when_file_changes() {
    let d = Dir::new();
    let mut m = Mcp::start(&d.0, &["--scip", "index.scip"]);
    let q = json!({"sql": "SELECT call AS c (extra.symbol) FROM 'app.ts'"});
    assert!(m.text("query", q.clone()).contains("S1"));
    // Re-index with another symbol id; make sure the mtime changes.
    std::thread::sleep(std::time::Duration::from_millis(20));
    write_index(&d.0.join("index.scip"), "S2");
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
    std::fs::File::options().write(true).open(d.0.join("index.scip")).unwrap().set_modified(later).unwrap();
    assert!(m.text("query", q).contains("S2"), "reloaded");
    let dry = m.text("mutate", json!({"sql": "RENAME SYMBOL 'S2' TO 'fetchUser'"}));
    assert!(dry.starts_with("dry run (apply=true to write): 3 edit(s)"), "{dry}");
}

#[test]
fn mcp_missing_index_and_cwd_argument() {
    let d = Dir::new();
    let mut m = Mcp::start(Path::new("/"), &["--scip", d.0.join("gone.scip").to_str().unwrap()]);
    let cwd = d.0.to_str().unwrap();
    let r = m.call("query", json!({"sql": "SELECT call FROM '*.ts'", "cwd": cwd}));
    assert_eq!(r["isError"], true);
    let r = m.call("mutate", json!({"sql": "DELETE call AS c FROM 'app.ts'", "cwd": cwd}));
    assert_eq!(r["isError"], true);
    assert!(r["content"][0]["text"].as_str().unwrap().contains("gone.scip"));

    let mut m = Mcp::start(Path::new("/"), &[]);
    let ok = m.text("query", json!({"sql": "SELECT call AS c (name) FROM 'app.ts'", "cwd": cwd}));
    assert!(ok.contains("getUser"), "{ok}");
    let r = m.call("mutate", json!({"cwd": cwd}));
    assert_eq!(r["isError"], true, "missing sql");
    std::fs::write(d.0.join("b.ts"), "foo();\nconst x;\n").unwrap();
    let warn = m.text("mutate", json!({"sql": "UPDATE call AS c FROM 'b.ts' SET c.name = 'bar'", "cwd": cwd}));
    assert!(warn.contains("\n! b.ts: file had syntax errors before"), "{warn}");
}
