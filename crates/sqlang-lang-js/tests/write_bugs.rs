use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use sqlang_core::{Category, CodeNode, Language, Options, Plan, Registry, Value, parse_statement, plan};
use sqlang_lang_js::JavaScript;

struct Dir(PathBuf);

impl Dir {
    fn new(source: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "sqlang-js-write-bugs-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("a.ts"), source).unwrap();
        Self(path)
    }

    fn plan(&self, sql: &str) -> Result<Plan, String> {
        let statement = parse_statement(sql).map_err(|e| e.to_string())?;
        plan(&statement, &Registry::new().register(JavaScript), &Options::new(&self.0))
            .map_err(|e| e.to_string())
    }

    fn after(&self, sql: &str) -> String {
        self.plan(sql).unwrap().changes[0].after.clone()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn extract(source: &str) -> Vec<CodeNode> {
    JavaScript.extract(Path::new("a.ts"), source).unwrap()
}

fn field<'a>(rows: &'a [CodeNode], name: &str) -> &'a CodeNode {
    rows.iter().find(|row| row.kind == "field" && row.name == name).unwrap()
}

#[test]
fn set_text_on_single_import_replaces_the_whole_declaration() {
    let source = "import { Foo } from \"./foo\";\n\nexport class A {}\n";
    let dir = Dir::new(source);
    let after = dir.after(
        "UPDATE import AS x FROM 'a.ts' SET x.text = 'import { Bar } from \"./bar\";' WHERE x.name = 'Foo'",
    );
    assert_eq!(after, "import { Bar } from \"./bar\";\n\nexport class A {}\n");
    let import = extract(source).into_iter().find(|row| row.kind == "import").unwrap();
    assert_eq!(import.text, "Foo");
    assert_eq!(&source[import.start..import.end], "Foo");
}

#[test]
fn set_text_on_multi_specifier_import_is_a_clear_error() {
    let dir = Dir::new("import { Foo, Baz } from \"./foo\";\n");
    let error = dir
        .plan("UPDATE import AS x FROM 'a.ts' SET x.text = 'import { Bar } from \"./bar\";' WHERE x.name = 'Foo'")
        .unwrap_err();
    assert!(
        error.ends_with("import has 2 specifiers; use SET x.name or edit the declaration"),
        "{error}"
    );
}

#[test]
fn class_fields_are_rows_with_metadata_spans_and_safe_delete() {
    let source = "const C = class { y = 1 };\nclass Fields {\n  readonly events = new Foo<number>();\n  static count: number = 1;\n  #x: string;\n  declare declared: boolean;\n  accessor value: number;\n  noInitializer: string;\n  @x() decorated = 1;\n  default = 1;\n}\n";
    let rows = extract(source);
    for name in ["y", "events", "count", "#x", "declared", "value", "noInitializer", "decorated", "default"] {
        let row = field(&rows, name);
        assert_eq!(row.category, Category::Variable, "{name}");
        assert_eq!(row.text, &source[row.start..row.end], "{name}");
        assert_eq!(row.name_span.map(|(s, e)| &source[s..e]), Some(name), "{name}");
        let (s, e) = row.stmt_span.unwrap();
        assert!(source[s..e].contains(name), "{name}");
    }
    let events = field(&rows, "events");
    assert_eq!(events.extra["readonly"], Value::Bool(true));
    assert_eq!(events.extra["static"], Value::Bool(false));
    assert_eq!(events.extra["private"], Value::Bool(false));
    assert!(!events.extra.contains_key("type"));
    let count = field(&rows, "count");
    assert_eq!(count.extra["static"], Value::Bool(true));
    assert_eq!(count.extra["readonly"], Value::Bool(false));
    assert_eq!(count.extra["type"], "number".into());
    assert_eq!(field(&rows, "#x").extra["private"], Value::Bool(true));
    assert_eq!(field(&rows, "#x").extra["type"], "string".into());
    assert_eq!(field(&rows, "declared").extra["type"], "boolean".into());
    assert_eq!(field(&rows, "value").extra["type"], "number".into());
    assert_eq!(field(&rows, "noInitializer").extra["type"], "string".into());

    let dir = Dir::new(source);
    let after = dir.after("UPDATE field AS v FROM 'a.ts' SET v.text = 'readonly events = 1;' WHERE v.name = 'events'");
    assert!(after.contains("  readonly events = 1;\n"), "{after}");
    let after = dir.after("DELETE field AS v FROM 'a.ts' WHERE v.name = 'events'");
    assert!(!after.contains("events"), "{after}");
    JavaScript.check(Path::new("a.ts"), &after).unwrap();
}

#[test]
fn upsert_with_doc_comment_replaces_the_attached_old_comment() {
    let source = "import { Foo } from \"./foo\";\n\n/** Old doc. */\nexport class A {\n  readonly events = new Foo<number>();\n}\n";
    let dir = Dir::new(source);
    let after = dir.after("UPSERT type INTO 'a.ts' VALUES ('/** New doc. */\nexport class A {}')");
    assert_eq!(after, "import { Foo } from \"./foo\";\n\n/** New doc. */\nexport class A {}\n");
}

#[test]
fn update_with_doc_comment_replaces_the_attached_old_comment() {
    let source = "/** Old doc. */\nexport class A {}\n";
    let dir = Dir::new(source);
    let after = dir.after("UPDATE class AS x FROM 'a.ts' SET x.text = '/** New doc. */\nexport class A {}' WHERE x.name = 'A'");
    assert_eq!(after, "/** New doc. */\nexport class A {}\n");
}

#[test]
fn update_without_doc_comment_keeps_the_attached_old_comment() {
    let source = "/** Old doc. */\nexport class A { old = 1; }\n";
    let dir = Dir::new(source);
    let after = dir.after("UPDATE class AS x FROM 'a.ts' SET x.text = 'export class A {}' WHERE x.name = 'A'");
    assert_eq!(after, "/** Old doc. */\nexport class A {}\n");
}
