//! SCIP smoke test with a hand-built index (no external indexer needed).

use std::path::PathBuf;

use protobuf::{EnumOrUnknown, Message};
use scip::types::{Document, Index, Occurrence, PositionEncoding, SymbolRole};
use sqlang_core::{Options, Registry, Value, execute_with, parse_statement, plan};
use sqlang_lang_js::JavaScript;

const API: &str = "export function getUser(id) { return id; }\n";
// Line 2 has a same-named method on another object: a different symbol.
const APP: &str = "import { getUser } from './api';\nconst f = getUser;\nrepo.getUser(1);\n";
const SYM: &str = "scip-typescript npm demo 1.0 api.ts/getUser().";
const OTHER: &str = "scip-typescript npm demo 1.0 repo.ts/Repo#getUser().";

fn occ(range: &[i32], symbol: &str, def: bool) -> Occurrence {
    let mut o = Occurrence::new();
    o.range = range.to_vec();
    o.symbol = symbol.into();
    o.symbol_roles = if def { SymbolRole::Definition as i32 } else { 0 };
    o
}

fn doc(path: &str, occs: Vec<Occurrence>, enc: PositionEncoding) -> Document {
    let mut d = Document::new();
    d.relative_path = path.into();
    d.occurrences = occs;
    d.position_encoding = EnumOrUnknown::new(enc);
    d
}

fn index() -> sqlang_core::SymbolIndex {
    let mut ix = Index::new();
    ix.documents = vec![
        doc("api.ts", vec![occ(&[0, 16, 23], SYM, true)], PositionEncoding::UTF8CodeUnitOffsetFromLineStart),
        doc(
            "app.ts",
            vec![occ(&[0, 9, 16], SYM, false), occ(&[1, 10, 17], SYM, false), occ(&[2, 5, 12], OTHER, false)],
            PositionEncoding::UTF16CodeUnitOffsetFromLineStart,
        ),
    ];
    sqlang_scip::from_bytes(&ix.write_to_bytes().unwrap()).unwrap()
}

fn project(app: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sqlang-scip-{}-{}", std::process::id(), app.len()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("api.ts"), API).unwrap();
    std::fs::write(dir.join("app.ts"), app).unwrap();
    dir
}

#[test]
fn rows_carry_symbols_and_rename_touches_only_that_symbol() {
    let dir = project(APP);
    let ix = index();
    let reg = Registry::new().register(JavaScript);
    let opts = Options::new(&dir).symbols(&ix);

    let out = execute_with("SELECT call AS c FROM 'app.ts' WHERE c.extra.method = 'getUser'", &reg, &opts).unwrap();
    assert_eq!(out.rows[0].extra["symbol"], Value::from(OTHER));
    let out = execute_with("SELECT function AS f FROM 'api.ts'", &reg, &opts).unwrap();
    assert_eq!(out.rows[0].extra["definition"], Value::Bool(true));

    let st = parse_statement("RENAME function AS f FROM 'api.ts' WHERE f.name = 'getUser' TO 'fetchUser'").unwrap();
    let p = plan(&st, &reg, &opts).unwrap();
    assert_eq!(p.edits(), 3, "definition, import, value use; not repo.getUser");
    let app = &p.changes.iter().find(|c| c.rel == "app.ts").unwrap().after;
    assert_eq!(app, "import { fetchUser } from './api';\nconst f = fetchUser;\nrepo.getUser(1);\n");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn stale_index_is_refused() {
    let dir = project("// edited\nimport { getUser } from './api';\nconst f = getUser;\nrepo.getUser(1);\n");
    let ix = index();
    let st = parse_statement(&format!("RENAME SYMBOL '{SYM}' TO 'x'")).unwrap();
    let err = plan(&st, &Registry::new().register(JavaScript), &Options::new(&dir).symbols(&ix)).unwrap_err();
    assert!(err.to_string().contains("out of date"), "{err}");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn garbage_is_not_an_index() {
    assert!(sqlang_scip::from_bytes(b"\xff\xff\xff not protobuf").is_err());
}
