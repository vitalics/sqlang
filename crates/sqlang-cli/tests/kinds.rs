//! Categories vs language-specific kinds, and generics (examples/js/types.ts).

mod common;
use common::run;
use sqlang_core::{Category, Registry, Value, execute};

fn names(q: &str) -> Vec<String> {
    run(q).rows.into_iter().map(|r| r.name).collect()
}

#[test]
fn category_type_spans_all_type_kinds() {
    let out = run("SELECT type AS t FROM 'types.ts'");
    let kinds: Vec<_> = out.rows.iter().map(|r| (r.kind, r.name.as_str())).collect();
    assert_eq!(
        kinds,
        [("interface", "Repo"), ("class", "Store"), ("typeAlias", "Pair"), ("enum", "Color")]
    );
    assert!(out.rows.iter().all(|r| r.category == Category::Type));
}

#[test]
fn kind_entity_matches_one_kind() {
    assert_eq!(names("SELECT interface FROM 'types.ts'"), ["Repo"]);
    assert_eq!(names("SELECT class FROM 'types.ts'"), ["Store"]);
    assert_eq!(names("SELECT enum FROM 'types.ts'"), ["Color"]);
    assert_eq!(names("SELECT typeAlias FROM 'types.ts'"), ["Pair"]);
}

#[test]
fn function_category_includes_methods_and_arrows() {
    let out = run("SELECT function AS f FROM 'types.ts'");
    let kinds: Vec<_> = out.rows.iter().map(|r| (r.kind, r.name.as_str())).collect();
    // `fn: (x: T) => R` is a function *type*, not an arrow: no row.
    assert_eq!(kinds, [("method", "find"), ("arrow", "id")]);
    assert_eq!(names("SELECT method FROM 'types.ts'"), ["find"]);
}

#[test]
fn module_category() {
    let out = run("SELECT module AS m FROM 'types.ts'");
    let kinds: Vec<_> = out.rows.iter().map(|r| (r.kind, r.name.as_str())).collect();
    assert_eq!(kinds, [("namespace", "Util"), ("module", "virtual:config")]);
}

#[test]
fn kind_and_category_are_queryable_fields() {
    assert_eq!(names("SELECT * AS x FROM 'types.ts' WHERE x.category = 'type' AND x.kind != 'class'"), ["Repo", "Pair", "Color"]);
}

#[test]
fn generics_on_definitions() {
    let out = run("SELECT * AS x FROM 'types.ts' WHERE x.generics.length > 0 AND x.category != 'call'");
    let g: Vec<_> = out.rows.iter().map(|r| (r.name.as_str(), r.generics.join(" | "))).collect();
    assert_eq!(
        g,
        [
            ("Repo", "T | K extends keyof T = keyof T".into()),
            ("Store", "T".into()),
            ("find", "R".into()),
            ("Pair", "A | B".into()),
            ("id", "T".into()),
        ]
    );
}

#[test]
fn generics_on_calls_are_type_arguments() {
    let out = run("SELECT call AS c FROM 'types.ts' WHERE c.name = 'useState'");
    assert_eq!(out.rows[0].generics, ["string | null"]);
}

#[test]
fn query_by_generic_parameter() {
    assert_eq!(names("SELECT type AS t FROM 'types.ts' WHERE t.generics[1] LIKE 'K extends%'"), ["Repo"]);
}

#[test]
fn heritage_in_extra() {
    let out = run("SELECT class AS c FROM 'types.ts'");
    let e = &out.rows[0].extra;
    assert_eq!(e["extends"], Value::from("Base<T>"));
    assert_eq!(e["implements"], Value::List(vec!["Repo<T>".into(), "Iterable<T>".into()]));
    assert_eq!(e["abstract"], Value::Bool(true));
    let out = run("SELECT interface AS i FROM 'types.ts'");
    assert_eq!(out.rows[0].extra["extends"], Value::List(vec!["Base".into(), "Disposable".into()]));
    let out = run("SELECT enum AS e FROM 'types.ts'");
    assert_eq!(out.rows[0].extra["const"], Value::Bool(true));
}

#[test]
fn unknown_entity_lists_categories_and_kinds() {
    let reg = Registry::new().register(sqlang_lang_js::JavaScript);
    let e = execute("SELECT struct FROM '*.ts'", &reg, &common::examples()).unwrap_err().to_string();
    assert!(e.contains("unknown entity 'struct'"), "{e}");
    assert!(e.contains("type") && e.contains("interface"), "{e}");
}

#[test]
fn every_emitted_kind_is_declared() {
    use sqlang_core::Language;
    let declared: Vec<_> = sqlang_lang_js::JavaScript.kinds().iter().map(|k| k.name).collect();
    for r in run("SELECT * FROM '*.ts'").rows {
        assert!(declared.contains(&r.kind), "undeclared kind {}", r.kind);
    }
}
