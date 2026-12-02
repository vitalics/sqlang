//! Imports and re-exports are queryable and renameable without changing aliases.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use sqlang_core::{Options, Registry, Value, execute, parse_statement, plan};
use sqlang_lang_js::JavaScript;

struct Project(PathBuf);

impl Project {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "sqlang-imports-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.0.join(name), text).unwrap();
    }

    fn query(&self, sql: &str) -> Vec<Value> {
        execute(sql, &Registry::new().register(JavaScript), &self.0)
            .unwrap()
            .projected()
    }

    fn apply(&self, sql: &str) {
        let statement = parse_statement(sql).unwrap();
        plan(
            &statement,
            &Registry::new().register(JavaScript),
            &Options::new(&self.0),
        )
        .unwrap()
        .apply()
        .unwrap();
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn named_imports_are_searchable_by_imported_name_and_source() {
    let p = Project::new();
    p.write(
        "use.ts",
        "import { old as local, other } from './lib';\nlocal();\n",
    );
    let rows = p.query(
        "SELECT import AS i (name, extra.source, extra.local) FROM '*.ts' WHERE i.name = 'old'",
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].get(&Value::from("name")), Value::from("old"));
    assert_eq!(
        rows[0]
            .get(&Value::from("extra"))
            .get(&Value::from("source")),
        Value::from("./lib")
    );
    assert_eq!(
        rows[0]
            .get(&Value::from("extra"))
            .get(&Value::from("local")),
        Value::from("local")
    );
}

#[test]
fn default_namespace_and_type_imports_are_queryable() {
    let p = Project::new();
    p.write(
        "use.ts",
        "import defaultThing from './default';\nimport * as tools from './tools';\nimport type { User as LocalUser } from './types';\n",
    );
    let rows = p.query("SELECT import AS i (name, extra.source, extra.local) FROM '*.ts'");
    assert_eq!(rows.len(), 3);
    let names: Vec<_> = rows.iter().map(|row| row.get(&Value::from("name"))).collect();
    assert_eq!(
        names,
        [
            Value::from("defaultThing"),
            Value::from("tools"),
            Value::from("User"),
        ]
    );
    assert_eq!(
        rows[2]
            .get(&Value::from("extra"))
            .get(&Value::from("local")),
        Value::from("LocalUser")
    );
}

#[test]
fn renaming_imported_symbol_keeps_local_alias() {
    let p = Project::new();
    p.write(
        "use.ts",
        "import { old as local } from './lib';\nlocal();\n",
    );
    p.apply("UPDATE import AS i FROM '*.ts' SET i.name = 'fresh' WHERE i.name = 'old'");
    assert_eq!(
        std::fs::read_to_string(p.0.join("use.ts")).unwrap(),
        "import { fresh as local } from './lib';\nlocal();\n"
    );
}

#[test]
fn reexports_are_searchable_and_rename_the_source_name() {
    let p = Project::new();
    p.write("index.ts", "export { old as publicName } from './lib';\n");
    let rows = p.query(
        "SELECT export AS e (name, extra.source, extra.exported) FROM '*.ts' WHERE e.name = 'old'",
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0]
            .get(&Value::from("extra"))
            .get(&Value::from("exported")),
        Value::from("publicName")
    );
    p.apply("UPDATE export AS e FROM '*.ts' SET e.name = 'fresh' WHERE e.name = 'old'");
    assert_eq!(
        std::fs::read_to_string(p.0.join("index.ts")).unwrap(),
        "export { fresh as publicName } from './lib';\n"
    );
}

#[test]
fn rename_that_creates_duplicate_import_binding_is_rejected() {
    let p = Project::new();
    let source = "import { first, second } from './lib';\nconsole.log(first, second);\n";
    p.write("use.ts", source);
    let statement = parse_statement(
        "UPDATE import AS i FROM '*.ts' SET i.name = 'second' WHERE i.name = 'first'",
    )
    .unwrap();
    let result = plan(
        &statement,
        &Registry::new().register(JavaScript),
        &Options::new(&p.0),
    );
    assert!(
        result.is_err(),
        "duplicate local import binding must be refused"
    );
    assert_eq!(std::fs::read_to_string(p.0.join("use.ts")).unwrap(), source);
}
