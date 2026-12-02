//! Write paths must stay inside the selected project, including after a plan is built.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use sqlang_core::{Options, Plan, Registry, parse_statement, plan};
use sqlang_lang_js::JavaScript;

struct Sandbox {
    root: PathBuf,
    cwd: PathBuf,
    outside: PathBuf,
}

impl Sandbox {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "sqlang-write-boundaries-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let cwd = root.join("project");
        let outside = root.join("outside");
        std::fs::create_dir_all(&cwd).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        Self { root, cwd, outside }
    }

    fn plan(&self, sql: &str) -> Result<Plan, String> {
        let statement = parse_statement(sql).map_err(|e| e.to_string())?;
        plan(
            &statement,
            &Registry::new().register(JavaScript),
            &Options::new(&self.cwd),
        )
        .map_err(|e| e.to_string())
    }

    fn rejected(&self, sql: &str) {
        match self.plan(sql) {
            Err(_) => {}
            Ok(plan) => {
                assert!(plan.apply().is_err(), "write escaped cwd: {sql}");
            }
        }
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn absolute_insert_and_upsert_paths_are_rejected() {
    let s = Sandbox::new();
    let target = s.outside.join("absolute.ts");
    let path = target.display();
    s.rejected(&format!(
        "INSERT INTO '{path}' VALUES ('export const x = 1;')"
    ));
    s.rejected(&format!(
        "UPSERT function INTO '{path}' VALUES ('function f() {{}}')"
    ));
    assert!(!target.exists());
}

#[test]
fn absolute_path_inside_project_is_rejected_too() {
    let s = Sandbox::new();
    let target = s.cwd.join("absolute.ts");
    let path = target.display();
    s.rejected(&format!(
        "INSERT INTO '{path}' VALUES ('export const x = 1;')"
    ));
    assert!(!target.exists());
}

#[test]
fn parent_traversal_is_rejected_for_existing_and_new_targets() {
    let s = Sandbox::new();
    let existing = s.outside.join("existing.ts");
    std::fs::write(&existing, "function f() {}\n").unwrap();
    s.rejected("INSERT INTO '../outside/new.ts' VALUES ('export const x = 1;')");
    s.rejected(
        "UPSERT function INTO '../outside/existing.ts' VALUES ('function f() { return 1 }')",
    );
    assert!(!s.outside.join("new.ts").exists());
    assert_eq!(
        std::fs::read_to_string(existing).unwrap(),
        "function f() {}\n"
    );
}

#[test]
fn parent_component_is_rejected_even_when_it_stays_inside_project() {
    let s = Sandbox::new();
    std::fs::create_dir(s.cwd.join("src")).unwrap();
    s.rejected("INSERT INTO 'src/../same.ts' VALUES ('export const x = 1;')");
    assert!(!s.cwd.join("same.ts").exists());
}

#[test]
fn git_metadata_and_unknown_file_types_cannot_be_mutated() {
    let s = Sandbox::new();
    std::fs::create_dir(s.cwd.join(".git")).unwrap();
    s.rejected("INSERT INTO '.git/hooks.ts' VALUES ('export const x = 1;')");
    s.rejected("INSERT INTO 'notes.txt' VALUES ('unparsed text')");
    assert!(!s.cwd.join(".git/hooks.ts").exists());
    assert!(!s.cwd.join("notes.txt").exists());
}

#[test]
fn ordinary_nested_source_file_remains_writable() {
    let s = Sandbox::new();
    let plan = s
        .plan("INSERT INTO 'src/deep/new.ts' VALUES ('export const x = 1;')")
        .unwrap();
    plan.apply().unwrap();
    assert_eq!(
        std::fs::read_to_string(s.cwd.join("src/deep/new.ts")).unwrap(),
        "export const x = 1;\n"
    );
}

#[cfg(unix)]
#[test]
fn symlinked_parent_and_target_are_rejected() {
    use std::os::unix::fs::symlink;

    let s = Sandbox::new();
    symlink(&s.outside, s.cwd.join("linked")).unwrap();
    s.rejected("INSERT INTO 'linked/new.ts' VALUES ('export const x = 1;')");
    assert!(!s.outside.join("new.ts").exists());

    let existing = s.outside.join("existing.ts");
    std::fs::write(&existing, "function f() {}\n").unwrap();
    symlink(&existing, s.cwd.join("linked.ts")).unwrap();
    s.rejected("UPSERT function INTO 'linked.ts' VALUES ('function f() { return 1 }')");
    assert_eq!(
        std::fs::read_to_string(existing).unwrap(),
        "function f() {}\n"
    );
}

#[cfg(unix)]
#[test]
fn update_does_not_follow_source_symlink_outside_project() {
    use std::os::unix::fs::symlink;

    let s = Sandbox::new();
    let existing = s.outside.join("outside.ts");
    std::fs::write(&existing, "old();\n").unwrap();
    symlink(&existing, s.cwd.join("linked.ts")).unwrap();
    if let Ok(plan) = s.plan("UPDATE call AS c FROM '*.ts' SET c.name = 'fresh' WHERE c.name = 'old'") {
        assert!(plan.apply().is_err() || plan.is_empty());
    }
    assert_eq!(std::fs::read_to_string(existing).unwrap(), "old();\n");
}

#[cfg(unix)]
#[test]
fn apply_rechecks_parent_after_it_becomes_a_symlink() {
    use std::os::unix::fs::symlink;

    let s = Sandbox::new();
    let inside = s.cwd.join("sub");
    std::fs::create_dir(&inside).unwrap();
    let plan = s
        .plan("INSERT INTO 'sub/new.ts' VALUES ('export const x = 1;')")
        .unwrap();
    std::fs::remove_dir(&inside).unwrap();
    symlink(&s.outside, &inside).unwrap();
    assert!(plan.apply().is_err());
    assert!(!s.outside.join("new.ts").exists());
}

#[test]
fn stale_second_file_prevents_all_writes() {
    let s = Sandbox::new();
    let a = s.cwd.join("a.ts");
    let b = s.cwd.join("b.ts");
    std::fs::write(&a, "old();\n").unwrap();
    std::fs::write(&b, "old();\n").unwrap();
    let plan = s
        .plan("UPDATE call AS c FROM '*.ts' SET c.name = 'fresh' WHERE c.name = 'old'")
        .unwrap();
    assert_eq!(plan.changes.len(), 2);
    std::fs::write(&b, "changed();\n").unwrap();
    assert!(plan.apply().is_err());
    assert_eq!(std::fs::read_to_string(a).unwrap(), "old();\n");
    assert_eq!(std::fs::read_to_string(b).unwrap(), "changed();\n");
}

#[test]
fn syntax_error_in_second_file_prevents_all_writes() {
    let s = Sandbox::new();
    let a = s.cwd.join("a.ts");
    let b = s.cwd.join("b.ts");
    std::fs::write(&a, "while (true) { old(); }\n").unwrap();
    std::fs::write(&b, "old();\n").unwrap();
    let error = s
        .plan("UPDATE call AS c FROM '*.ts' SET c.text = 'break' WHERE c.name = 'old'")
        .unwrap_err();
    assert!(error.contains("would break the file"), "{error}");
    assert_eq!(
        std::fs::read_to_string(a).unwrap(),
        "while (true) { old(); }\n"
    );
    assert_eq!(std::fs::read_to_string(b).unwrap(), "old();\n");
}
