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
    let source = "const C = class { y = 1 };\nclass Fields {\n  readonly events = new Foo<number>();\n  static count: number = 1;\n  #x: string;\n  declare declared: boolean;\n  accessor value: number;\n  private accessor hidden: number;\n  private secret: string;\n  noInitializer: string;\n  @x() decorated = 1;\n  default = 1;\n}\n";
    let rows = extract(source);
    for name in ["y", "events", "count", "#x", "declared", "value", "hidden", "secret", "noInitializer", "decorated", "default"] {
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
    assert_eq!(events.stmt_span.map(|(s, e)| &source[s..e]), Some("readonly events = new Foo<number>();"));
    assert_eq!(field(&rows, "decorated").stmt_span.map(|(s, e)| &source[s..e]), Some("@x() decorated = 1;"));
    let count = field(&rows, "count");
    assert_eq!(count.extra["static"], Value::Bool(true));
    assert_eq!(count.extra["readonly"], Value::Bool(false));
    assert_eq!(count.extra["type"], "number".into());
    assert_eq!(field(&rows, "#x").extra["private"], Value::Bool(true));
    assert_eq!(field(&rows, "#x").extra["type"], "string".into());
    assert_eq!(field(&rows, "declared").extra["type"], "boolean".into());
    assert_eq!(field(&rows, "value").extra["type"], "number".into());
    assert_eq!(field(&rows, "hidden").extra["private"], Value::Bool(true));
    assert_eq!(field(&rows, "secret").extra["private"], Value::Bool(true));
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


#[cfg(test)]
mod properties {
    use super::*;
    use proptest::prelude::*;

    #[derive(Debug)]
    struct UpsertCase {
        source: String,
        kind: &'static str,
        statement: String,
    }

    fn upsert_case() -> impl Strategy<Value = UpsertCase> {
        (0..3u8, any::<bool>(), any::<bool>()).prop_map(|(kind, old_doc, detached)| {
            let (kind_name, statement) = match kind {
                0 => ("class", "export class A { readonly value = 1; }"),
                1 => ("function", "export function target() {}"),
                _ => ("import", "import { Foo } from \"./foo\";"),
            };
            let old = if old_doc { "/** Old doc. */\n" } else { "" };
            let gap = if detached { "\n" } else { "" };
            UpsertCase {
                source: format!("{old}{gap}{statement}\n"),
                kind: kind_name,
                statement: statement.to_owned(),
            }
        })
    }

    fn sql_string(text: &str) -> String {
        text.replace('\\', "\\\\").replace('\'', "\\'").replace('\n', "\\n")
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(256))]

        #[test]
        fn upsert_roundtrip_is_idempotent_and_deduplicates_docs(case in upsert_case()) {
            let dir = Dir::new(&case.source);
            let same = format!("UPSERT {} INTO 'a.ts' VALUES ('{}')", case.kind, sql_string(&case.statement));
            let planned = dir.plan(&same).unwrap();
            assert!(planned.changes.first().is_none_or(|change| change.after == case.source));
            JavaScript.check(Path::new("a.ts"), planned.changes.first().map_or(&case.source, |change| &change.after)).unwrap();

            let dir = Dir::new(&case.source);
            let replacement = format!("/** New doc. */\n{}", case.statement);
            let sql = format!("UPSERT {} INTO 'a.ts' VALUES ('{}')", case.kind, sql_string(&replacement));
            let after = dir.after(&sql);
            assert_eq!(after.matches("/** New doc. */").count(), 1);
            assert!(after.contains(&format!("/** New doc. */\n{}", case.statement)));
            JavaScript.check(Path::new("a.ts"), &after).unwrap();
        }
    }
}


#[test]
fn doc_comment_replacement_respects_blocks_continuity_and_blank_lines() {
    for (source, expected) in [
        (
            "/** First.\n * Second.\n */\n/// Third.\nexport class A {}\n",
            "/** New doc. */\nexport class A {}\n",
        ),
        (
            "/** Detached. */\n\nexport class A {}\n",
            "/** Detached. */\n\n/** New doc. */\nexport class A {}\n",
        ),
        (
            "// Ordinary comment.\nexport class A {}\n",
            "// Ordinary comment.\n/** New doc. */\nexport class A {}\n",
        ),
    ] {
        let dir = Dir::new(source);
        let after = dir.after("UPSERT class INTO 'a.ts' VALUES ('/** New doc. */\nexport class A {}')");
        assert_eq!(after, expected);
    }
}


#[test]
fn fuzz_member_call_name_span_stays_within_the_full_callee() {
    let source = "l.l()";
    let rows = extract(source);
    let call = rows.iter().find(|row| row.kind == "call").unwrap();
    assert_eq!(call.name, "l.l");
    assert_eq!(call.name_span.map(|(s, e)| &source[s..e]), Some("l"));
    assert_eq!(call.text, source);
}


#[test]
fn backend_version_and_upsert_match_count_are_exact() {
    assert_eq!(JavaScript.version(), concat!(env!("CARGO_PKG_VERSION"), "+2"));
    let dir = Dir::new("class A { old = 1; }\nclass B { old = 1; }\n");
    let planned = dir.plan("UPSERT type INTO 'a.ts' VALUES ('class A {}', 'class B {}')").unwrap();
    assert_eq!(planned.matched, 2);
    assert_eq!(planned.changes[0].after, "class A {}\nclass B {}\n");
}
