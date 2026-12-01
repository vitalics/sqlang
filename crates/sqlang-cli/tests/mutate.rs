//! UPDATE / DELETE / INSERT / UPSERT end-to-end on temp dirs with the JS backend.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use sqlang_core::{Options, Plan, Registry, parse_statement, plan};
use sqlang_lang_js::JavaScript;

struct Dir(PathBuf);

impl Dir {
    fn new(files: &[(&str, &str)]) -> Dir {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!("sqlang-mutate-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&p).unwrap();
        for (name, src) in files {
            let f = p.join(name);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, src).unwrap();
        }
        Dir(p)
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.join(name)).unwrap()
    }

    fn plan(&self, sql: &str) -> Result<Plan, String> {
        let st = parse_statement(sql).map_err(|e| e.to_string())?;
        plan(&st, &Registry::new().register(JavaScript), &Options::new(&self.0)).map_err(|e| e.to_string())
    }

    /// Plan, apply, return the new content of `file`.
    fn apply(&self, sql: &str, file: &str) -> String {
        self.plan(sql).unwrap().apply().unwrap();
        self.read(file)
    }

    fn err(&self, sql: &str) -> String {
        self.plan(sql).err().unwrap_or_else(|| panic!("expected an error for {sql}"))
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const A: &str = "\
import { x } from './x';

export function getUser(id: string) {
  return fetch(id);
}

export function unused() {
  return 0;
}

class Repo {
  load() {
    return getUser('r');
  }
}

const twice = (n: number) => n * 2;
let p = 1, q = 2;
const a = getUser('1');
getUser('2');
";

fn dir() -> Dir {
    Dir::new(&[("a.ts", A)])
}

// ---------- UPDATE ----------

#[test]
fn rename_call_sites_dry_run_writes_nothing() {
    let d = dir();
    let p = d.plan("UPDATE call AS c FROM '*.ts' SET c.name = 'fetchUser' WHERE c.name = 'getUser'").unwrap();
    assert_eq!(p.edits(), 3);
    let diff = p.diff();
    assert!(diff.contains("-const a = getUser('1');") && diff.contains("+const a = fetchUser('1');"), "{diff}");
    assert_eq!(d.read("a.ts"), A, "dry run must not write");
}

#[test]
fn rename_definition_method_and_arrow() {
    let d = dir();
    let out = d.apply("UPDATE function AS f FROM '*.ts' SET f.name = 'fetchUser' WHERE f.name = 'getUser'", "a.ts");
    assert!(out.contains("export function fetchUser(id: string) {"));
    let out = d.apply("UPDATE method AS m FROM '*.ts' SET m.name = 'fetch' WHERE m.name = 'load'", "a.ts");
    assert!(out.contains("  fetch() {"));
    let out = d.apply("UPDATE arrow AS f FROM '*.ts' SET f.name = 'double' WHERE f.name = 'twice'", "a.ts");
    assert!(out.contains("const double = (n: number) => n * 2;"));
}

#[test]
fn set_text_replaces_whole_node_and_limit_applies() {
    let d = dir();
    let out = d.apply("UPDATE call AS c FROM '*.ts' SET c.text = 'load(9)' WHERE c.name = 'getUser' LIMIT 1", "a.ts");
    assert!(out.contains("return load(9);"));
    assert_eq!(out.matches("getUser(").count(), 3, "LIMIT 1: other calls untouched");
}

#[test]
fn set_name_on_anonymous_is_an_error() {
    let d = Dir::new(&[("b.ts", "run(function () {});\n")]);
    let e = d.err("UPDATE function AS f FROM '*.ts' SET f.name = 'x'");
    assert!(e.contains("has no renameable name"), "{e}");
}

#[test]
fn overlapping_updates_are_refused() {
    let d = Dir::new(&[("b.ts", "f(f(1));\n")]);
    let e = d.err("UPDATE call AS c FROM '*.ts' SET c.text = 'g()'");
    assert!(e.contains("overlapping edits"), "{e}");
}

#[test]
fn update_that_breaks_syntax_is_refused() {
    let d = dir();
    let e = d.err("UPDATE function AS f FROM '*.ts' SET f.text = 'function (' WHERE f.name = 'unused'");
    assert!(e.contains("would break the file"), "{e}");
    assert_eq!(d.read("a.ts"), A);
}

#[test]
fn set_rejects_unknown_field_and_foreign_alias() {
    let d = dir();
    assert!(d.err("UPDATE call AS c FROM '*.ts' SET c.line = 3").contains("cannot SET 'line'"));
    assert!(d.err("UPDATE call AS c FROM '*.ts' SET x.name = 'a'").contains("not the UPDATE alias"));
}

// ---------- DELETE ----------

#[test]
fn delete_exported_function_with_its_line_and_one_blank() {
    let out = dir().apply("DELETE function AS f FROM '*.ts' WHERE f.name = 'unused'", "a.ts");
    assert!(!out.contains("unused"));
    assert!(!out.contains("\n\n\n"), "no double blank line left:\n{out}");
    assert!(out.contains("}\n\nclass Repo"), "{out}");
}

#[test]
fn delete_method_arrow_and_call_statement() {
    let d = dir();
    let out = d.apply("DELETE method AS m FROM '*.ts' WHERE m.name = 'load'", "a.ts");
    assert!(out.contains("class Repo {\n}"), "{out}");
    let out = d.apply("DELETE arrow AS f FROM '*.ts' WHERE f.name = 'twice'", "a.ts");
    assert!(!out.contains("twice"), "whole const removed:\n{out}");
    let out = d.apply("DELETE call AS c FROM '*.ts' WHERE c.args[0] = '2'", "a.ts");
    assert!(!out.contains("getUser('2')"));
    assert!(out.ends_with("const a = getUser('1');\n"), "{out}");
}

#[test]
fn delete_refuses_non_statements() {
    let d = dir();
    assert!(d.err("DELETE call AS c FROM '*.ts' WHERE c.name = 'fetch'").contains("not a standalone statement"));
    assert!(d.err("DELETE variable AS v FROM '*.ts' WHERE v.name = 'p'").contains("not a standalone statement"));
}

#[test]
fn delete_nested_matches_keeps_outer_edit_only() {
    let d = Dir::new(&[("b.ts", "function outer() {\n  function inner() {}\n}\nkeep();\n")]);
    let p = d.plan("DELETE function AS f FROM '*.ts'").unwrap();
    assert_eq!(p.edits(), 1);
    p.apply().unwrap();
    assert_eq!(d.read("b.ts"), "keep();\n");
}

// ---------- INSERT ----------

#[test]
fn insert_after_and_before_anchor_with_indent() {
    let d = dir();
    let out = d.apply(
        "INSERT INTO 'a.ts' AFTER (SELECT function AS f WHERE f.name = 'getUser') VALUES ('export function two() {\\n  return 2;\\n}')",
        "a.ts",
    );
    assert!(out.contains("}\n\nexport function two() {\n  return 2;\n}\n\nexport function unused()"), "{out}");
    let out = d.apply("INSERT INTO 'a.ts' BEFORE (SELECT method AS m WHERE m.name = 'load') VALUES ('save() {}')", "a.ts");
    assert!(out.contains("class Repo {\n  save() {}\n\n  load() {"), "indented like the anchor:\n{out}");
}

#[test]
fn insert_at_start_end_and_new_file() {
    let d = dir();
    let out = d.apply("INSERT INTO 'a.ts' AT END VALUES ('export const z = 1;')", "a.ts");
    assert!(out.ends_with("getUser('2');\n\nexport const z = 1;\n"));
    let out = d.apply("INSERT INTO 'a.ts' AT START VALUES ('// header')", "a.ts");
    assert!(out.starts_with("// header\n\nimport"));
    let p = d.plan("INSERT INTO 'lib/new.ts' VALUES ('export const n = 1;')").unwrap();
    assert!(p.diff().contains("--- /dev/null"));
    p.apply().unwrap();
    assert_eq!(d.read("lib/new.ts"), "export const n = 1;\n");
}

#[test]
fn insert_anchor_errors() {
    let d = dir();
    assert!(d.err("INSERT INTO 'a.ts' AFTER (SELECT function AS f WHERE f.name = 'nope') VALUES ('x;')").contains("anchor not found"));
    assert!(d.err("INSERT INTO 'a.ts' AFTER (SELECT call AS c WHERE c.name = 'getUser') VALUES ('x;')").contains("ambiguous"));
    assert!(d.err("INSERT INTO 'missing.ts' AFTER (SELECT call AS c) VALUES ('x;')").contains("does not exist"));
}

// ---------- UPSERT ----------

#[test]
fn upsert_replaces_existing_and_appends_new() {
    let d = dir();
    let p = d.plan("UPSERT function INTO 'a.ts' VALUES ('export function unused() { return 42 }', 'export function brandNew() {}')").unwrap();
    assert_eq!(p.edits(), 2);
    p.apply().unwrap();
    let out = d.read("a.ts");
    assert!(out.contains("export function unused() { return 42 }\n"));
    assert_eq!(out.matches("function unused").count(), 1);
    assert!(out.ends_with("getUser('2');\n\nexport function brandNew() {}\n"), "{out}");
}

#[test]
fn upsert_is_idempotent() {
    let d = dir();
    let sql = "UPSERT function INTO 'a.ts' VALUES ('export function unused() { return 42 }')";
    let once = d.apply(sql, "a.ts");
    assert!(d.plan(sql).unwrap().is_empty(), "second run: no changes");
    assert_eq!(d.read("a.ts"), once);
}

#[test]
fn upsert_creates_file_and_reports_errors() {
    let d = dir();
    assert_eq!(d.apply("UPSERT type INTO 'types.ts' VALUES ('export interface U { id: string }')", "types.ts"), "export interface U { id: string }\n");
    assert!(d.err("UPSERT function INTO 'a.ts' VALUES ('const x = 1;')").contains("no named function"));
    let d2 = Dir::new(&[("b.ts", "function f() {}\nfunction f() {}\n")]);
    assert!(d2.err("UPSERT function INTO 'b.ts' VALUES ('function f() { return 1 }')").contains("2 matches"));
}

// ---------- safety ----------

#[test]
fn apply_refuses_when_file_changed_after_plan() {
    let d = dir();
    let p = d.plan("DELETE function AS f FROM '*.ts' WHERE f.name = 'unused'").unwrap();
    std::fs::write(d.0.join("a.ts"), "// edited meanwhile\n").unwrap();
    let e = p.apply().unwrap_err().to_string();
    assert!(e.contains("changed on disk"), "{e}");
    assert_eq!(d.read("a.ts"), "// edited meanwhile\n");
}

#[test]
fn already_broken_file_warns_instead_of_failing() {
    // `const x;` is recovered by oxc but reported as a syntax error.
    let d = Dir::new(&[("b.ts", "foo();\nconst x;\n")]);
    let p = d.plan("UPDATE call AS c FROM '*.ts' SET c.name = 'bar'").unwrap();
    assert_eq!(p.edits(), 1);
    assert!(p.warnings.iter().any(|w| w.contains("had syntax errors before")), "{:?}", p.warnings);
}

#[test]
fn select_is_not_a_write_and_write_is_not_a_query() {
    let d = dir();
    assert!(d.err("SELECT call FROM '*.ts'").contains("SELECT does not change files"));
    let e = sqlang_core::parse("DELETE call FROM '*.ts'").unwrap_err().to_string();
    assert!(e.contains("write statement"), "{e}");
}

#[test]
fn string_escapes_in_values() {
    let d = dir();
    let out = d.apply("INSERT INTO 'a.ts' VALUES ('const s = \\'q\\';\\n\\tconst t = 1;')", "a.ts");
    assert!(out.ends_with("const s = 'q';\n\tconst t = 1;\n"), "{out:?}");
}

// ---------- CLI and MCP ----------

fn bin(dir: &Path, args: &[&str]) -> (bool, String, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_sqlang")).args(args).current_dir(dir).output().unwrap();
    (o.status.success(), String::from_utf8(o.stdout).unwrap(), String::from_utf8(o.stderr).unwrap())
}

#[test]
fn cli_dry_run_then_write() {
    let d = dir();
    let sql = "DELETE function AS f FROM '*.ts' WHERE f.name = 'unused'";
    let (ok, out, err) = bin(&d.0, &[sql]);
    assert!(ok && out.contains("-export function unused() {") && err.contains("dry run: 1 edit(s)"), "{out}{err}");
    assert_eq!(d.read("a.ts"), A);
    let (ok, _, err) = bin(&d.0, &["--write", sql]);
    assert!(ok && err.contains("applied 1 edit(s)"), "{err}");
    assert!(!d.read("a.ts").contains("unused"));
    let (ok, out, _) = bin(&d.0, &["--json", "UPSERT function INTO 'a.ts' VALUES ('function k() {}')"]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert!(ok && v["applied"] == false && v["files"][0]["path"] == "a.ts" && v["edits"] == 1, "{v}");
}

#[test]
fn cli_reports_refusals_with_failure_exit() {
    let d = dir();
    let (ok, _, err) = bin(&d.0, &["--write", "DELETE call AS c FROM '*.ts' WHERE c.name = 'fetch'"]);
    assert!(!ok && err.contains("not a standalone statement"), "{err}");
    assert_eq!(d.read("a.ts"), A);
}

#[test]
fn mcp_mutate_dry_run_apply_and_query_stays_read_only() {
    use std::io::Write;
    let d = dir();
    let call = |id: u32, name: &str, args: serde_json::Value| {
        serde_json::json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":name,"arguments":args}})
    };
    let sql = "UPDATE call AS c FROM '*.ts' SET c.name = 'fetchUser' WHERE c.name = 'getUser'";
    let reqs = [
        serde_json::json!({"jsonrpc":"2.0","id":0,"method":"tools/list"}),
        call(1, "mutate", serde_json::json!({ "sql": sql, "format": "json" })),
        call(2, "query", serde_json::json!({ "sql": sql })),
        call(3, "mutate", serde_json::json!({ "sql": sql, "apply": true, "format": "json" })),
    ];
    let mut child = Command::new(env!("CARGO_BIN_EXE_sqlang"))
        .arg("mcp")
        .current_dir(&d.0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let input: String = reqs.iter().map(|r| r.to_string() + "\n").collect();
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    let out = String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap();
    let r: Vec<serde_json::Value> = out.lines().map(|l| serde_json::from_str(l).unwrap()).collect();

    let tools = &r[0]["result"]["tools"];
    assert_eq!(tools[1]["name"], "mutate");
    assert_eq!(tools[1]["annotations"]["destructiveHint"], true);
    assert_eq!(tools[0]["annotations"]["readOnlyHint"], true);

    let dry = &r[1]["result"]["structuredContent"];
    assert_eq!((dry["applied"].clone(), dry["edits"].clone()), (false.into(), 3.into()));
    assert!(dry["diff"].as_str().unwrap().contains("+const a = fetchUser('1');"));

    assert_eq!(r[2]["result"]["isError"], true, "query tool refuses writes");
    assert_eq!(r[3]["result"]["structuredContent"]["applied"], true);
    assert_eq!(d.read("a.ts").matches("fetchUser(").count(), 3);
}

#[test]
fn mcp_mutate_compact_is_plain_diff() {
    use std::io::Write;
    let d = dir();
    let req = serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"mutate","arguments":{
        "sql": "DELETE function AS f FROM '*.ts' WHERE f.name = 'unused'"}}});
    let mut child = Command::new(env!("CARGO_BIN_EXE_sqlang")).arg("mcp").current_dir(&d.0)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(format!("{req}\n").as_bytes()).unwrap();
    let out = String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap();
    let r: serde_json::Value = serde_json::from_str(out.lines().next().unwrap()).unwrap();
    let text = r["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("dry run (apply=true to write): 1 edit(s) in 1 file(s)\n--- a/a.ts"), "{text}");
    assert!(text.contains("\n-export function unused() {"));
}
