#![no_main]

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use arbitrary::Arbitrary;
use libfuzzer_sys::fuzz_target;
use sqlang_core::{Language, Options, Registry, parse_statement, plan};
use sqlang_lang_js::JavaScript;

#[derive(Arbitrary, Debug)]
struct Input {
    kind: u8,
    old_doc: bool,
    detached: bool,
}

fn sql_string(text: &str) -> String {
    text.replace('\\', "\\\\").replace('\'', "\\'").replace('\n', "\\n")
}

fn directory() -> &'static PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let path = std::env::temp_dir().join(format!("sqlang-upsert-fuzz-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        path
    })
}

fn run(kind: &str, source: &str, value: &str) {
    let dir = directory();
    let path = dir.join("input.ts");
    std::fs::write(&path, source).unwrap();
    let sql = format!("UPSERT {kind} INTO 'input.ts' VALUES ('{}')", sql_string(value));
    let statement = parse_statement(&sql).unwrap();
    let registry = Registry::new().register(JavaScript);
    let planned = plan(&statement, &registry, &Options::new(dir)).unwrap();
    let after = planned.changes.first().map_or(source, |change| &change.after);
    assert_eq!(after, source);
    JavaScript.check(Path::new("input.ts"), after).unwrap();
}

fuzz_target!(|input: Input| {
    let (kind, statement) = match input.kind % 3 {
        0 => ("class", "export class A { readonly value = 1; }"),
        1 => ("function", "export function target() {}"),
        _ => ("import", "import { Foo } from \"./foo\";"),
    };
    let old = if input.old_doc { "/** Old doc. */\n" } else { "" };
    let gap = if input.detached { "\n" } else { "" };
    let source = format!("{old}{gap}{statement}\n");
    run(kind, &source, statement);

    let replacement = format!("/** New doc. */\n{statement}");
    let dir = directory();
    std::fs::write(dir.join("input.ts"), &source).unwrap();
    let sql = format!("UPSERT {kind} INTO 'input.ts' VALUES ('{}')", sql_string(&replacement));
    let parsed = parse_statement(&sql).unwrap();
    let registry = Registry::new().register(JavaScript);
    let planned = plan(&parsed, &registry, &Options::new(dir)).unwrap();
    let after = &planned.changes[0].after;
    assert_eq!(after.matches("/** New doc. */").count(), 1);
    assert!(after.contains(&format!("/** New doc. */\n{statement}")));
    JavaScript.check(Path::new("input.ts"), after).unwrap();
});
