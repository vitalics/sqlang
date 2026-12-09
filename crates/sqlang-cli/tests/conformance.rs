//! Cross-language conformance: the same scenario run on every code backend.
//! A failure here means one language behaves differently from the others for
//! something an agent relies on (navigation, rename, delete, safety).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use sqlang_core::{CodeNode, Language, Options, Registry, Value, execute, parse_statement, plan};

struct DocCase {
    source: &'static str,
    value: &'static str,
    expected: &'static str,
    without_value: &'static str,
    without_expected: &'static str,
}

struct Case {
    lang: &'static dyn Language,
    file: &'static str,
    source: &'static str,
    /// Name of a function / method to find, and how its deletable statement starts.
    target: &'static str,
    target_stmt_prefix: &'static str,
    /// A definition to DELETE.
    unused: &'static str,
    /// Method call `obj.svc.<old>(1)`: renamed with SET name, receiver must stay.
    old_method: &'static str,
    renamed_call: &'static str,
    /// Aliased import: (imported name, local alias).
    import: (&'static str, Option<&'static str>),
    /// The import line after `SET i.local = 'k'`.
    realiased: Option<&'static str>,
    /// A function the backend must mark `extra.test`; `None` = language has no such convention.
    test_fn: Option<&'static str>,
    /// Replacement text that is not valid code in this language.
    broken: &'static str,
    /// A valid three-argument call used for argument replacement.
    arg_source: &'static str,
    arg_after: &'static str,
    doc: Option<DocCase>,
}

const CASES: &[Case] = &[
    Case {
        lang: &sqlang_lang_js::JavaScript,
        file: "a.ts",
        source: "import { helper as h } from './util';\n\nexport function target(a: number) {\n  return a;\n}\n\nfunction unused() {}\n\nobj.svc.oldName(1);\n",
        target: "target",
        target_stmt_prefix: "export function target",
        unused: "unused",
        old_method: "oldName",
        renamed_call: "obj.svc.newName(1)",
        import: ("helper", Some("h")),
        realiased: Some("import { helper as k } from './util';"),
        test_fn: None, // JS tests are calls: test('x', ...)
        broken: "function (",
        arg_source: "tri(1, 2, 3);\n",
        arg_after: "tri(1, 99, 3);\n",
        doc: Some(DocCase {
            source: "/** Old doc. */\nexport function target() {}\n",
            value: "/** New doc. */\nexport function target(a: number) {\n  return a;\n}",
            expected: "/** New doc. */\nexport function target(a: number) {\n  return a;\n}\n",
            without_value: "export function target(a: number) {\n  return a;\n}",
            without_expected: "/** Old doc. */\nexport function target(a: number) {\n  return a;\n}\n",
        }),
    },
    Case {
        lang: &sqlang_lang_py::Python,
        file: "a.py",
        source: "from util import helper as h\n\ndef target(a):\n    return a\n\ndef unused():\n    pass\n\ndef test_checks():\n    pass\n\nobj.svc.old_name(1)\n",
        target: "target",
        target_stmt_prefix: "def target",
        unused: "unused",
        old_method: "old_name",
        renamed_call: "obj.svc.new_name(1)",
        import: ("helper", Some("h")),
        realiased: Some("from util import helper as k"),
        test_fn: Some("test_checks"),
        broken: "def (:",
        arg_source: "tri(1, 2, 3)\n",
        arg_after: "tri(1, 99, 3)\n",
        doc: Some(DocCase {
            source: "# Old doc.\ndef target():\n    pass\n",
            value: "# New doc.\ndef target(a):\n    return a",
            expected: "# New doc.\ndef target(a):\n    return a\n",
            without_value: "def target(a):\n    return a",
            without_expected: "# Old doc.\ndef target(a):\n    return a\n",
        }),
    },
    Case {
        lang: &sqlang_lang_rust::Rust,
        file: "a.rs",
        source: "use crate::util::helper as h;\n\npub fn target(a: i32) -> i32 {\n    a\n}\n\nfn unused() {}\n\n#[test]\nfn checks() {}\n\nfn run() { obj.svc.old_name(1); }\n",
        target: "target",
        target_stmt_prefix: "pub fn target",
        unused: "unused",
        old_method: "old_name",
        renamed_call: "obj.svc.new_name(1)",
        import: ("helper", Some("h")),
        realiased: Some("use crate::util::helper as k;"),
        test_fn: Some("checks"),
        broken: "fn (",
        arg_source: "fn run(){tri(1, 2, 3); }\n",
        arg_after: "fn run(){tri(1, 99, 3); }\n",
        doc: Some(DocCase {
            source: "/// Old doc.\npub fn target() {}\n",
            value: "/// New doc.\npub fn target(a: i32) -> i32 {\n    a\n}",
            expected: "/// New doc.\npub fn target(a: i32) -> i32 {\n    a\n}\n",
            without_value: "pub fn target(a: i32) -> i32 {\n    a\n}",
            without_expected: "/// Old doc.\npub fn target(a: i32) -> i32 {\n    a\n}\n",
        }),
    },
    Case {
        lang: &sqlang_lang_go::Go,
        file: "a_test.go",
        source: "package p\n\nimport h \"example.com/util\"\n\nfunc Target(a int) int {\n\treturn a\n}\n\nfunc Unused() {}\n\nfunc TestChecks(t *testing.T) {}\n\nfunc run() { obj.svc.OldName(1) }\n",
        target: "Target",
        target_stmt_prefix: "func Target",
        unused: "Unused",
        old_method: "OldName",
        renamed_call: "obj.svc.NewName(1)",
        import: ("util", Some("h")),
        realiased: Some("import k \"example.com/util\""),
        test_fn: Some("TestChecks"),
        broken: "func (",
        arg_source: "package p\nfunc run(){tri(1, 2, 3)}\n",
        arg_after: "package p\nfunc run(){tri(1, 99, 3)}\n",
        doc: Some(DocCase {
            source: "package p\n\n// Old doc.\nfunc Target() {}\n",
            value: "// New doc.\nfunc Target(a int) int {\n\treturn a\n}",
            expected: "package p\n\n// New doc.\nfunc Target(a int) int {\n\treturn a\n}\n",
            without_value: "func Target(a int) int {\n\treturn a\n}",
            without_expected: "package p\n\n// Old doc.\nfunc Target(a int) int {\n\treturn a\n}\n",
        }),
    },
    Case {
        lang: &sqlang_lang_csharp::CSharp,
        file: "A.cs",
        source: "using H = Example.Util;\n\npublic class C\n{\n    public int Target(int a) { return a; }\n\n    void Unused() {}\n\n    [Fact]\n    public void Checks() {}\n\n    void Run() { obj.svc.OldName(1); }\n}\n",
        target: "Target",
        target_stmt_prefix: "public int Target",
        unused: "Unused",
        old_method: "OldName",
        renamed_call: "obj.svc.NewName(1)",
        import: ("Example.Util", Some("H")),
        realiased: Some("using k = Example.Util;"),
        test_fn: Some("Checks"),
        broken: "void (",
        arg_source: "class C { void Run(){tri(1, 2, 3);} }\n",
        arg_after: "class C { void Run(){tri(1, 99, 3);} }\n",
        doc: None,
    },
    Case {
        lang: &sqlang_lang_java::Java,
        file: "A.java",
        source: "import java.util.List;\nclass A {\n  void target() {}\n  void unused() {}\n  @Test void checks() {}\n  void run() { obj.svc.oldName(1); }\n}\n",
        target: "target",
        target_stmt_prefix: "void target",
        unused: "unused",
        old_method: "oldName",
        renamed_call: "obj.svc.newName(1)",
        import: ("List", None),
        realiased: None,
        test_fn: Some("checks"),
        broken: "void (",
        arg_source: "class C { void run(){tri(1, 2, 3);} }\n",
        arg_after: "class C { void run(){tri(1, 99, 3);} }\n",
        doc: None,
    },
    Case {
        lang: &sqlang_lang_kotlin::Kotlin,
        file: "A.kt",
        source: "import demo.util.helper as h\nclass A {\n  fun target() {}\n  fun unused() {}\n  @Test fun checks() {}\n  fun run() { obj.svc.oldName(1) }\n}\n",
        target: "target",
        target_stmt_prefix: "fun target",
        unused: "unused",
        old_method: "oldName",
        renamed_call: "obj.svc.newName(1)",
        import: ("helper", Some("h")),
        realiased: Some("import demo.util.helper as k"),
        test_fn: Some("checks"),
        broken: "fun (",
        arg_source: "fun run(){tri(1, 2, 3)}\n",
        arg_after: "fun run(){tri(1, 99, 3)}\n",
        doc: None,
    },
    Case {
        lang: &sqlang_lang_c::C,
        file: "a.c",
        source: "#include \"util.h\"\n\nint target(int a) {\n  return a;\n}\n\nvoid unused(void) {}\n\nvoid run(void) { obj.svc.old_name(1); }\n",
        target: "target",
        target_stmt_prefix: "int target",
        unused: "unused",
        old_method: "old_name",
        renamed_call: "obj.svc.new_name(1)",
        import: ("util.h", None),
        realiased: None,
        test_fn: None,
        broken: "int (",
        arg_source: "void run(void){tri(1, 2, 3);}\n",
        arg_after: "void run(void){tri(1, 99, 3);}\n",
        doc: None,
    },
    Case {
        lang: &sqlang_lang_cpp::Cpp,
        file: "a.cpp",
        source: "#include \"util.hpp\"\n\nint target(int a) {\n  return a;\n}\n\nvoid unused(void) {}\n\nvoid run() { obj.svc.old_name(1); }\n",
        target: "target",
        target_stmt_prefix: "int target",
        unused: "unused",
        old_method: "old_name",
        renamed_call: "obj.svc.new_name(1)",
        import: ("util.hpp", None),
        realiased: None,
        test_fn: None,
        broken: "int (",
        arg_source: "void run(){tri(1, 2, 3);}\n",
        arg_after: "void run(){tri(1, 99, 3);}\n",
        doc: None,
    },
];

fn registry() -> Registry {
    Registry::new()
        .register(sqlang_lang_js::JavaScript)
        .register(sqlang_lang_py::Python)
        .register(sqlang_lang_rust::Rust)
        .register(sqlang_lang_go::Go)
        .register(sqlang_lang_csharp::CSharp)
        .register(sqlang_lang_java::Java)
        .register(sqlang_lang_kotlin::Kotlin)
        .register(sqlang_lang_cpp::Cpp)
        .register(sqlang_lang_c::C)
}

struct Dir(PathBuf);

impl Dir {
    fn new(case: &Case) -> Dir {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!(
            "sqlang-conf-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(p.join(case.file), case.source).unwrap();
        Dir(p)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn rows(case: &Case) -> Vec<CodeNode> {
    case.lang
        .extract(Path::new(case.file), case.source)
        .unwrap_or_else(|e| panic!("{}: {e}", case.lang.id()))
}

fn slice(case: &Case, span: Option<(usize, usize)>) -> Option<&'static str> {
    span.map(|(s, e)| &case.source[s..e])
}

/// Run a write statement as a dry run; return the planned new file content.
fn planned(case: &Case, dir: &Dir, sql: &str) -> Result<String, String> {
    let st = parse_statement(sql).map_err(|e| e.to_string())?;
    let p = plan(&st, &registry(), &Options::new(&dir.0)).map_err(|e| e.to_string())?;
    Ok(p.changes.first().map_or_else(
        || std::fs::read_to_string(dir.0.join(case.file)).unwrap(),
        |c| c.after.clone(),
    ))
}

fn each(test: impl Fn(&Case)) {
    for case in CASES {
        test(case);
    }
}

#[test]
fn definition_found_with_name_and_statement_spans() {
    each(|c| {
        let rows = rows(c);
        let f = rows
            .iter()
            .find(|r| r.category == sqlang_core::Category::Function && r.name == c.target)
            .unwrap_or_else(|| panic!("{}: no function {}", c.lang.id(), c.target));
        assert_eq!(
            slice(c, f.name_span),
            Some(c.target),
            "{}: name_span",
            c.lang.id()
        );
        let stmt = slice(c, f.stmt_span).unwrap_or_else(|| panic!("{}: no stmt_span", c.lang.id()));
        assert!(
            stmt.starts_with(c.target_stmt_prefix),
            "{}: stmt starts {stmt:?}",
            c.lang.id()
        );
        assert_eq!(
            &c.source[f.start..f.end],
            f.text,
            "{}: text == source[start..end]",
            c.lang.id()
        );
    });
}

#[test]
fn delete_removes_definition_and_file_still_parses() {
    each(|c| {
        let d = Dir::new(c);
        let after = planned(
            c,
            &d,
            &format!(
                "DELETE function AS f FROM '{}' WHERE f.name = '{}'",
                c.file, c.unused
            ),
        )
        .unwrap_or_else(|e| panic!("{}: {e}", c.lang.id()));
        assert!(
            !after.contains(c.unused),
            "{}: still there:\n{after}",
            c.lang.id()
        );
        c.lang
            .check(Path::new(c.file), &after)
            .unwrap_or_else(|e| panic!("{}: broken after delete: {e}\n{after}", c.lang.id()));
    });
}

#[test]
fn method_call_rename_keeps_the_receiver() {
    each(|c| {
        let d = Dir::new(c);
        let new = c
            .renamed_call
            .trim_start_matches("obj.svc.")
            .trim_end_matches("(1)");
        let sql = format!(
            "UPDATE call AS x FROM '{}' SET x.name = '{new}' WHERE x.extra.method = '{}'",
            c.file, c.old_method
        );
        let after = planned(c, &d, &sql).unwrap_or_else(|e| panic!("{}: {e}", c.lang.id()));
        assert!(
            after.contains(c.renamed_call),
            "{}: expected {}:\n{after}",
            c.lang.id(),
            c.renamed_call
        );
    });
}

#[test]
fn aliased_import_has_imported_name_and_local_alias() {
    each(|c| {
        let rows = rows(c);
        let imp = rows
            .iter()
            .find(|r| r.kind == "import")
            .unwrap_or_else(|| panic!("{}: no import row", c.lang.id()));
        assert_eq!(
            imp.category,
            sqlang_core::Category::Import,
            "{}",
            c.lang.id()
        );
        assert_eq!(
            (imp.name.as_str(), imp.extra.get("local")),
            (c.import.0, c.import.1.map(Value::from).as_ref()),
            "{}",
            c.lang.id()
        );
    });
}

#[test]
fn test_functions_are_marked() {
    each(|c| {
        let rows = rows(c);
        let marked: Vec<&str> = rows
            .iter()
            .filter(|r| r.extra.get("test") == Some(&Value::Bool(true)))
            .map(|r| r.name.as_str())
            .collect();
        match c.test_fn {
            Some(t) => assert_eq!(marked, [t], "{}", c.lang.id()),
            None => assert!(marked.is_empty(), "{}: {marked:?}", c.lang.id()),
        }
    });
}

#[test]
fn edit_that_breaks_syntax_is_refused() {
    each(|c| {
        let d = Dir::new(c);
        let sql = format!(
            "UPDATE function AS f FROM '{}' SET f.text = '{}' WHERE f.name = '{}'",
            c.file, c.broken, c.target
        );
        let err = planned(c, &d, &sql).expect_err(c.lang.id());
        assert!(
            err.contains("would break the file"),
            "{}: {err}",
            c.lang.id()
        );
    });
}

#[test]
fn every_emitted_kind_is_declared_and_category_matches() {
    each(|c| {
        for r in rows(c) {
            let def = c.lang.kinds().iter().find(|k| k.name == r.kind);
            let def = def.unwrap_or_else(|| panic!("{}: undeclared kind {}", c.lang.id(), r.kind));
            assert_eq!(def.category, r.category, "{}: {}", c.lang.id(), r.kind);
            assert_eq!(r.lang, c.lang.id());
        }
    });
}

#[test]
fn names_in_source_promise_holds() {
    // The name prefilter skips files that do not contain the name, so a backend
    // claiming names_in_source must never invent a name.
    each(|c| {
        if !c.lang.names_in_source() {
            return;
        }
        for r in rows(c) {
            if r.name.starts_with('<') || r.name == "*" {
                continue;
            }
            assert!(
                c.source.contains(&r.name),
                "{}: {} name {:?} not in source",
                c.lang.id(),
                r.kind,
                r.name
            );
        }
    });
}

#[test]
fn name_query_matches_with_and_without_prefilter() {
    // Same rows whether or not the prefilter can kick in (IN list with a
    // literal that is not in the file disables nothing, but must not drop rows).
    each(|c| {
        let d = Dir::new(c);
        let reg = registry();
        let q1 = format!(
            "SELECT function AS f FROM '{}' WHERE f.name = '{}'",
            c.file, c.target
        );
        let q2 = format!(
            "SELECT function AS f FROM '{}' WHERE f.name IN ('{}', 'zz_absent')",
            c.file, c.target
        );
        let a = execute(&q1, &reg, &d.0).unwrap().rows.len();
        let b = execute(&q2, &reg, &d.0).unwrap().rows.len();
        assert_eq!((a, b), (1, 1), "{}", c.lang.id());
        let none = execute(
            &format!("SELECT * AS x FROM '{}' WHERE x.name = 'zz_absent'", c.file),
            &reg,
            &d.0,
        )
        .unwrap();
        assert!(none.rows.is_empty(), "{}", c.lang.id());
    });
}

#[test]
fn every_backend_declares_writes_and_version() {
    each(|c| {
        assert!(c.lang.supports_writes(), "{}", c.lang.id());
        assert!(!c.lang.version().is_empty());
        assert!(
            c.lang
                .extensions()
                .iter()
                .any(|e| c.file.ends_with(&format!(".{e}"))),
            "{}",
            c.lang.id()
        );
    });
}

#[test]
fn set_local_renames_only_the_import_alias() {
    each(|c| {
        let d = Dir::new(c);
        let sql = format!(
            "UPDATE import AS i FROM '{}' SET i.local = 'k' WHERE i.name = '{}'",
            c.file, c.import.0
        );
        match c.realiased {
            Some(expected) => {
                let after = planned(c, &d, &sql).unwrap_or_else(|e| panic!("{}: {e}", c.lang.id()));
                assert!(
                    after.contains(expected),
                    "{}: expected {expected:?}:\n{after}",
                    c.lang.id()
                );
            }
            None => {
                let err = planned(c, &d, &sql).unwrap_err();
                assert!(err.contains("has no alias"), "{}: {err}", c.lang.id());
            }
        }
    });
}

#[test]
fn set_local_without_alias_is_an_error() {
    let case = &CASES[0];
    let d = Dir(std::env::temp_dir().join(format!("sqlang-conf-noalias-{}", std::process::id())));
    std::fs::create_dir_all(&d.0).unwrap();
    std::fs::write(d.0.join("b.ts"), "import { plain } from './x';\n").unwrap();
    let err = planned(case, &d, "UPDATE import AS i FROM 'b.ts' SET i.local = 'k'").unwrap_err();
    assert!(err.contains("has no alias"), "{err}");
}

#[test]
fn set_local_skips_identical_text_inside_imported_name_or_path() {
    for (lang, file, source, sql, expected) in [
        (
            "go",
            "a.go",
            "package p\nimport util \"x/util\"\n",
            "UPDATE import AS i FROM 'a.go' SET i.local = 'renamed' WHERE i.name = 'util'",
            "package p\nimport renamed \"x/util\"\n",
        ),
        (
            "py",
            "a.py",
            "import os.path as path\n",
            "UPDATE import AS i FROM 'a.py' SET i.local = 'renamed' WHERE i.name = 'os.path'",
            "import os.path as renamed\n",
        ),
    ] {
        let case = CASES.iter().find(|c| c.lang.id() == lang).unwrap();
        let d = Dir::new(case);
        std::fs::write(d.0.join(file), source).unwrap();
        let statement = parse_statement(sql).unwrap();
        let planned = plan(&statement, &registry(), &Options::new(&d.0)).unwrap();
        assert_eq!(planned.edits(), 1, "{lang}");
        assert_eq!(planned.changes[0].after, expected, "{lang}");
    }
}

#[test]
fn set_local_on_go_and_python_imports_without_alias_is_refused() {
    for (lang, file, source) in [
        ("go", "a.go", "package p\nimport \"x/util\"\n"),
        ("py", "a.py", "import os.path\n"),
    ] {
        let case = CASES.iter().find(|c| c.lang.id() == lang).unwrap();
        let d = Dir::new(case);
        std::fs::write(d.0.join(file), source).unwrap();
        let sql = format!("UPDATE import AS i FROM '{file}' SET i.local = 'renamed'");
        let statement = parse_statement(&sql).unwrap();
        let error = plan(&statement, &registry(), &Options::new(&d.0))
            .unwrap_err()
            .to_string();
        assert!(error.contains("has no alias"), "{lang}: {error}");
        assert_eq!(std::fs::read_to_string(d.0.join(file)).unwrap(), source);
    }
}

#[test]
fn set_local_ignores_alias_letters_inside_as_keyword() {
    let case = CASES.iter().find(|c| c.lang.id() == "py").unwrap();
    for (source, alias, expected) in [
        ("import util as a\n", "a", "import util as renamed\n"),
        ("import util as s\n", "s", "import util as renamed\n"),
    ] {
        let d = Dir::new(case);
        std::fs::write(d.0.join("a.py"), source).unwrap();
        let sql = format!(
            "UPDATE import AS i FROM 'a.py' SET i.local = 'renamed' WHERE i.extra.local = '{alias}'"
        );
        let statement = parse_statement(&sql).unwrap();
        let planned = plan(&statement, &registry(), &Options::new(&d.0)).unwrap();
        assert_eq!(planned.edits(), 1);
        assert_eq!(planned.changes[0].after, expected);
    }
}

#[test]
fn set_args_middle_preserves_other_arguments_in_every_backend() {
    each(|c| {
        let d = Dir::new(c);
        std::fs::write(d.0.join(c.file), c.arg_source).unwrap();
        let sql = format!(
            "UPDATE call AS x FROM '{}' SET x.args[1] = '99' WHERE x.name = 'tri'",
            c.file
        );
        let st = parse_statement(&sql).unwrap();
        let edits = plan(&st, &registry(), &Options::new(&d.0))
            .unwrap_or_else(|e| panic!("{}: {e}", c.lang.id()));
        assert_eq!(edits.edits(), 1, "{}", c.lang.id());
        assert_eq!(edits.changes[0].after, c.arg_after, "{}", c.lang.id());
        assert_eq!(
            std::fs::read_to_string(d.0.join(c.file)).unwrap(),
            c.arg_source
        );
    });
}

#[test]
fn set_args_handles_nested_delimiters_strings_and_trailing_comma() {
    let c = &CASES[0];
    let d = Dir::new(c);
    for (source, expected) in [
        (
            "tri(1, fn([1,2], {a: 'x,y'}), 'a,b');\n",
            "tri(1, replacement(), 'a,b');\n",
        ),
        ("tri(1, 2, 3,);\n", "tri(1, replacement(), 3,);\n"),
    ] {
        std::fs::write(d.0.join(c.file), source).unwrap();
        let st = parse_statement(
            "UPDATE call AS x FROM 'a.ts' SET x.args[1] = 'replacement()' WHERE x.name = 'tri'",
        )
        .unwrap();
        let edits = plan(&st, &registry(), &Options::new(&d.0)).unwrap();
        assert_eq!(edits.edits(), 1);
        assert_eq!(edits.changes[0].after, expected);
    }
}

#[test]
fn set_args_rejects_missing_index_and_supports_function_parameters() {
    let c = &CASES[0];
    let d = Dir::new(c);
    std::fs::write(d.0.join(c.file), "tri();\n").unwrap();
    let st =
        parse_statement("UPDATE call AS x FROM 'a.ts' SET x.args[0] = '42' WHERE x.name = 'tri'")
            .unwrap();
    let err = plan(&st, &registry(), &Options::new(&d.0))
        .unwrap_err()
        .to_string();
    assert!(err.contains("args[0] does not exist"), "{err}");
    assert!(parse_statement("UPDATE call AS x FROM 'a.ts' SET x.args = '42'").is_err());

    std::fs::write(d.0.join(c.file), "function tri(a, b, c) { return b; }\n").unwrap();
    let st = parse_statement(
        "UPDATE function AS f FROM 'a.ts' SET f.args[1] = 'renamed' WHERE f.name = 'tri'",
    )
    .unwrap();
    let edits = plan(&st, &registry(), &Options::new(&d.0)).unwrap();
    assert_eq!(edits.edits(), 1);
    assert_eq!(
        edits.changes[0].after,
        "function tri(a, renamed, c) { return b; }\n"
    );
}

#[test]
fn set_args_kotlin_trailing_lambda_edits_parenthesized_args_only() {
    // The trailing lambda is the call's last argument (`<fn>`); arguments in
    // the parentheses are safe to edit, the lambda itself is refused.
    let c = CASES.iter().find(|c| c.lang.id() == "kotlin").unwrap();
    let d = Dir::new(c);
    std::fs::write(d.0.join(c.file), "fun run() { tri(1, 2) { println(3) } }\n").unwrap();
    let rows = c.lang.extract(Path::new(c.file), "fun run() { tri(1, 2) { println(3) } }\n").unwrap();
    let tri: Vec<_> = rows.iter().filter(|r| r.kind == "call" && r.name.starts_with("tri")).collect();
    assert_eq!(tri.len(), 1, "one call row, not inner + outer");
    assert_eq!(tri[0].args, vec![Value::Num(1.0), Value::Num(2.0), Value::from("<fn>")]);
    let st = parse_statement("UPDATE call AS x FROM 'A.kt' SET x.args[1] = '99' WHERE x.name = 'tri'").unwrap();
    let p = plan(&st, &registry(), &Options::new(&d.0)).unwrap();
    assert_eq!(p.changes[0].after, "fun run() { tri(1, 99) { println(3) } }\n");
    let st = parse_statement("UPDATE call AS x FROM 'A.kt' SET x.args[2] = '{ }' WHERE x.name = 'tri'").unwrap();
    let err = plan(&st, &registry(), &Options::new(&d.0)).unwrap_err().to_string();
    assert!(err.contains("trailing lambda"), "{err}");
}

#[test]
fn set_args_refuses_rust_macro_argument_mismatch() {
    let c = CASES.iter().find(|c| c.lang.id() == "rust").unwrap();
    let d = Dir::new(c);
    std::fs::write(d.0.join(c.file), "fn run() { assert_eq!(1, 2); }\n").unwrap();
    let st = parse_statement(
        "UPDATE macro AS x FROM 'a.rs' SET x.args[1] = '99' WHERE x.name = 'assert_eq'",
    )
    .unwrap();
    let err = plan(&st, &registry(), &Options::new(&d.0))
        .unwrap_err()
        .to_string();
    assert!(err.contains("cannot locate args[1] safely"), "{err}");
}


#[test]
fn upsert_with_doc_comment_replaces_old_attached_doc_comment() {
    each(|c| {
        let Some(doc) = &c.doc else { return };
        let d = Dir::new(c);
        std::fs::write(d.0.join(c.file), doc.source).unwrap();
        let sql = format!("UPSERT function INTO '{}' VALUES ('{}')", c.file, doc.value);
        let after = planned(c, &d, &sql).unwrap_or_else(|e| panic!("{}: {e}", c.lang.id()));
        assert_eq!(after, doc.expected, "{}", c.lang.id());
    });
}

#[test]
fn upsert_without_doc_comment_keeps_old_attached_doc_comment() {
    each(|c| {
        let Some(doc) = &c.doc else { return };
        let d = Dir::new(c);
        std::fs::write(d.0.join(c.file), doc.source).unwrap();
        let sql = format!("UPSERT function INTO '{}' VALUES ('{}')", c.file, doc.without_value);
        let after = planned(c, &d, &sql).unwrap_or_else(|e| panic!("{}: {e}", c.lang.id()));
        assert_eq!(after, doc.without_expected, "{}", c.lang.id());
    });
}

#[test]
fn identical_update_reports_matched_rows_without_changes() {
    let c = &CASES[0];
    let d = Dir::new(c);
    let output = Command::new(env!("CARGO_BIN_EXE_sqlang"))
        .current_dir(&d.0)
        .args(["--compact", "UPDATE function AS f FROM 'a.ts' SET f.text = 'export function target(a: number) {\\n  return a;\\n}' WHERE f.name = 'target'"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&output.stderr).contains("matched 1 rows, result identical"));
}

#[test]
fn zero_match_update_and_delete_are_cli_errors() {
    each(|c| {
        let d = Dir::new(c);
        for operation in ["UPDATE function AS f", "DELETE function AS f"] {
            let mut sql = format!("{operation} FROM '{}' WHERE f.name = 'zz_absent'", c.file);
            if operation.starts_with("UPDATE") {
                sql = format!("{operation} FROM '{}' SET f.name = 'other' WHERE f.name = 'zz_absent'", c.file);
            }
            let output = Command::new(env!("CARGO_BIN_EXE_sqlang"))
                .current_dir(&d.0)
                .arg("--compact")
                .arg(&sql)
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(1), "{}: {sql}", c.lang.id());
            assert!(String::from_utf8_lossy(&output.stderr).contains("0 rows matched"), "{}: {sql}", c.lang.id());
        }
    });
}
