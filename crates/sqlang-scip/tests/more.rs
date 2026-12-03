//! SCIP loader details and every RENAME / write-planner branch not reached
//! by rename.rs.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use protobuf::{EnumOrUnknown, Message};
use scip::types::{Document, Index, Occurrence, PositionEncoding, SymbolRole};
use sqlang_core::{Options, Plan, Registry, SymbolIndex, Value, execute_with, parse_statement, plan};
use sqlang_lang_js::JavaScript;

fn occ(range: &[i32], symbol: &str, def: bool) -> Occurrence {
    let mut o = Occurrence::new();
    o.range = range.to_vec();
    o.symbol = symbol.into();
    o.symbol_roles = if def { SymbolRole::Definition as i32 } else { 0 };
    o
}

fn doc(path: &str, enc: PositionEncoding, occs: Vec<Occurrence>) -> Document {
    let mut d = Document::new();
    d.relative_path = path.into();
    d.position_encoding = EnumOrUnknown::new(enc);
    d.occurrences = occs;
    d
}

fn index(docs: Vec<Document>) -> SymbolIndex {
    let mut ix = Index::new();
    ix.documents = docs;
    sqlang_scip::from_bytes(&ix.write_to_bytes().unwrap()).unwrap()
}

struct Dir(PathBuf);

impl Dir {
    fn new(files: &[(&str, &str)]) -> Dir {
        static N: AtomicU64 = AtomicU64::new(0);
        let p = std::env::temp_dir().join(format!("sqlang-scip-more-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&p).unwrap();
        for (f, s) in files {
            std::fs::write(p.join(f), s).unwrap();
        }
        Dir(p)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn reg() -> Registry {
    Registry::new().register(JavaScript)
}

fn run(dir: &Dir, ix: Option<&SymbolIndex>, sql: &str) -> Result<Plan, String> {
    let mut o = Options::new(&dir.0);
    if let Some(ix) = ix {
        o = o.symbols(ix);
    }
    plan(&parse_statement(sql).map_err(|e| e.to_string())?, &reg(), &o).map_err(|e| e.to_string())
}

fn after(p: &Plan, rel: &str) -> String {
    p.changes.iter().find(|c| c.rel == rel).unwrap().after.clone()
}

const U8: PositionEncoding = PositionEncoding::UTF8CodeUnitOffsetFromLineStart;

// ---------- loader ----------

#[test]
fn load_reads_a_file_and_reports_missing_ones() {
    let d = Dir::new(&[]);
    let mut ix = Index::new();
    ix.documents = vec![doc("a.ts", U8, vec![occ(&[0, 0, 1], "s", true)])];
    std::fs::write(d.0.join("index.scip"), ix.write_to_bytes().unwrap()).unwrap();
    let loaded = sqlang_scip::load(&d.0.join("index.scip")).unwrap();
    assert_eq!(loaded.docs.len(), 1);
    let err = sqlang_scip::load(&d.0.join("missing.scip")).unwrap_err();
    assert!(err.contains("missing.scip"), "{err}");
}

#[test]
fn ranges_encodings_and_empty_symbols() {
    let ix = index(vec![doc(
        "a.ts",
        PositionEncoding::UTF32CodeUnitOffsetFromLineStart,
        vec![
            occ(&[0, 1, 2, 3], "multi", false), // 4-element range
            occ(&[0, 1], "bad", false),         // malformed: dropped
            occ(&[-1, 0, 1], "neg", false),     // negative: dropped
            occ(&[0, 0, 1], "", false),         // no symbol: dropped
        ],
    )]);
    let d = &ix.docs[Path::new("a.ts")];
    assert_eq!(d.encoding, sqlang_core::SymbolEncoding::Utf32);
    let names: Vec<_> = d.occurrences.iter().map(|o| o.symbol.as_str()).collect();
    assert_eq!(names, ["multi"]);
    assert_eq!((d.occurrences[0].end_line, d.occurrences[0].end_col), (2, 3));
}

#[test]
fn utf32_and_utf16_columns_resolve_to_byte_offsets() {
    // 'é' is 2 bytes / 1 UTF-16 unit / 1 char; '😀' is 4 bytes / 2 units / 1 char.
    let src = "é😀 foo\n";
    let mk = |enc, col| index(vec![doc("a.ts", enc, vec![occ(&[0, col, col + 3], "s", false)])]);
    let r32 = mk(PositionEncoding::UTF32CodeUnitOffsetFromLineStart, 3);
    let r16 = mk(PositionEncoding::UTF16CodeUnitOffsetFromLineStart, 4);
    for ix in [r32, r16] {
        let o = &ix.docs[Path::new("a.ts")].resolve(src)[0];
        assert_eq!(&src[o.start..o.end], "foo");
    }
    // Column past the end of the line: dropped instead of panicking.
    let past = mk(PositionEncoding::UTF16CodeUnitOffsetFromLineStart, 40);
    assert!(past.docs[Path::new("a.ts")].resolve(src).is_empty());
}

// ---------- RENAME branches ----------

const API: &str = "export function getUser(id) { return id; }\nexport function getUserB(id) { return id; }\n";

fn api_index() -> SymbolIndex {
    index(vec![doc("api.ts", U8, vec![occ(&[0, 16, 23], "S1", true), occ(&[1, 16, 24], "S2", true)])])
}

#[test]
fn rename_ambiguous_symbols_lists_candidates() {
    let d = Dir::new(&[("api.ts", API)]);
    let err = run(&d, Some(&api_index()), "RENAME function AS f FROM 'api.ts' WHERE f.name LIKE 'getUser%' TO 'x'").unwrap_err();
    assert!(err.contains("2 different symbols") && err.contains("S1") && err.contains("S2"), "{err}");
}

#[test]
fn rename_rows_without_symbols() {
    let d = Dir::new(&[("api.ts", API)]);
    let empty = index(vec![]);
    let err = run(&d, Some(&empty), "RENAME function AS f FROM 'api.ts' WHERE f.name = 'getUser' TO 'x'").unwrap_err();
    assert!(err.contains("1 row(s) matched, none has a symbol") && err.contains("out of date"), "{err}");
}

#[test]
fn rename_symbol_missing_from_index() {
    let d = Dir::new(&[("api.ts", API)]);
    let err = run(&d, Some(&api_index()), "RENAME SYMBOL 'nope' TO 'x'").unwrap_err();
    assert!(err.contains("does not occur in the index"), "{err}");
}

#[test]
fn rename_file_deleted_since_indexing() {
    let d = Dir::new(&[]);
    let err = run(&d, Some(&api_index()), "RENAME SYMBOL 'S1' TO 'x'").unwrap_err();
    assert!(err.contains("not on disk") && err.contains("out of date"), "{err}");
}

#[test]
fn rename_text_mismatch_is_stale() {
    // Same length, different word: positions fit, text does not.
    let d = Dir::new(&[("api.ts", "export function getUser(id) { return id; }\nexport function getXser(id) { return id; }\n")]);
    let ix = index(vec![doc("api.ts", U8, vec![occ(&[0, 16, 23], "S", true), occ(&[1, 16, 23], "S", false)])]);
    let err = run(&d, Some(&ix), "RENAME SYMBOL 'S' TO 'x'").unwrap_err();
    assert!(err.contains("api.ts:2") && err.contains("'getUser'") && err.contains("'getXser'"), "{err}");
}

#[test]
fn local_symbols_stay_in_their_file() {
    let a = "function f() { let v = 1; return v; }\n";
    let b = "function g() { let v = 2; return v; }\n";
    let d = Dir::new(&[("a.ts", a), ("b.ts", b)]);
    // Both files use `local 0`; they are different symbols.
    let occs = || vec![occ(&[0, 19, 20], "local 0", true), occ(&[0, 33, 34], "local 0", false)];
    let ix = index(vec![doc("a.ts", U8, occs()), doc("b.ts", U8, occs())]);
    let p = run(&d, Some(&ix), "RENAME variable AS v FROM 'a.ts' WHERE v.name = 'v' TO 'w'").unwrap();
    assert_eq!(p.changes.len(), 1, "only a.ts");
    assert_eq!(after(&p, "a.ts"), "function f() { let w = 1; return w; }\n");
}

#[test]
fn rows_get_symbol_and_definition_flags() {
    let d = Dir::new(&[("api.ts", API)]);
    let ix = api_index();
    let out = execute_with("SELECT function AS f FROM 'api.ts' WHERE f.extra.symbol = 'S2'", &reg(), &Options::new(&d.0).symbols(&ix)).unwrap();
    assert_eq!(out.rows.len(), 1);
    assert_eq!(out.rows[0].name, "getUserB");
    assert_eq!(out.rows[0].extra["definition"], Value::Bool(true));
}

// ---------- other planner branches ----------

#[test]
fn set_accepts_numbers_and_booleans_but_not_lists() {
    let d = Dir::new(&[("a.ts", "f(1);\ng(2);\n")]);
    let p = run(&d, None, "UPDATE call AS c FROM 'a.ts' SET c.text = 42 WHERE c.name = 'f'").unwrap();
    assert_eq!(after(&p, "a.ts"), "42;\ng(2);\n");
    let p = run(&d, None, "UPDATE call AS c FROM 'a.ts' SET c.text = TRUE WHERE c.name = 'g'").unwrap();
    assert_eq!(after(&p, "a.ts"), "f(1);\ntrue;\n");
    let err = run(&d, None, "UPDATE call AS c FROM 'a.ts' SET c.text = c.args WHERE c.name = 'f'").unwrap_err();
    assert!(err.contains("expected a string"), "{err}");
}

#[test]
fn delete_on_a_shared_line_removes_only_the_statement() {
    let d = Dir::new(&[("a.ts", "a(); b();\n")]);
    let p = run(&d, None, "DELETE call AS c FROM 'a.ts' WHERE c.name = 'a'").unwrap();
    assert_eq!(after(&p, "a.ts"), " b();\n");
}

#[test]
fn appends_add_a_newline_when_the_file_lacks_one() {
    let d = Dir::new(&[("a.ts", "export const a = 1;")]);
    let p = run(&d, None, "INSERT INTO 'a.ts' AT END VALUES ('export const b = 2;')").unwrap();
    assert_eq!(after(&p, "a.ts"), "export const a = 1;\n\nexport const b = 2;\n");
    let p = run(&d, None, "UPSERT function INTO 'a.ts' VALUES ('function n() {}')").unwrap();
    assert_eq!(after(&p, "a.ts"), "export const a = 1;\n\nfunction n() {}\n");
}

#[test]
fn upsert_with_a_kind_entity_names_it_in_errors() {
    let d = Dir::new(&[("a.ts", "")]);
    let err = run(&d, None, "UPSERT arrow INTO 'a.ts' VALUES ('function n() {}')").unwrap_err();
    assert!(err.contains("no named arrow"), "{err}");
    let err = run(&d, None, "UPSERT functionDefinition INTO 'a.ts' VALUES ('const x = 1;')").unwrap_err();
    assert!(err.contains("no named call/function"), "{err}");
}

#[test]
fn typed_ranges_from_newer_indexers_are_read() {
    // scip-go and other current indexers write `single_line_range` /
    // `multi_line_range` instead of the deprecated `range` array.
    use scip::types::{MultiLineRange, SingleLineRange};
    let mut single = Occurrence::new();
    single.symbol = "S".into();
    let mut r = SingleLineRange::new();
    (r.line, r.start_character, r.end_character) = (2, 5, 12);
    single.set_single_line_range(r);
    let mut multi = Occurrence::new();
    multi.symbol = "M".into();
    let mut m = MultiLineRange::new();
    (m.start_line, m.start_character, m.end_line, m.end_character) = (1, 0, 3, 4);
    multi.set_multi_line_range(m);
    // Typed range wins over a stale legacy array on the same occurrence.
    let mut both = Occurrence::new();
    both.symbol = "B".into();
    both.range = vec![9, 9, 9];
    let mut r = SingleLineRange::new();
    (r.line, r.start_character, r.end_character) = (0, 1, 2);
    both.set_single_line_range(r);
    let ix = index(vec![doc("a.go", U8, vec![single, multi, both])]);
    let o = &ix.docs[Path::new("a.go")].occurrences;
    let got: Vec<_> = o.iter().map(|o| (o.symbol.as_str(), o.line, o.col, o.end_line, o.end_col)).collect();
    assert_eq!(got, [("S", 2, 5, 2, 12), ("M", 1, 0, 3, 4), ("B", 0, 1, 0, 2)]);
}
