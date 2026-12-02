//! Query grammar: what parses into what, and how errors read.

use sqlang_core::{Dir, parse};

#[test]
fn spec_example_parses() {
    let q = parse("SELECT functionDefinition as fn FROM '*.test.ts' WHERE fn.args[0] === 'simple test' LIMIT 1").unwrap();
    assert_eq!(q.entity, "functionDefinition");
    assert_eq!(q.alias, "fn");
    assert_eq!(q.from, vec!["*.test.ts"]);
    assert!(q.filter.is_some());
    assert_eq!(q.limit, Some(1));
    assert_eq!(q.fields, None, "no field list → default fields");
}

#[test]
fn alias_defaults_to_entity_name() {
    let q = parse("SELECT call FROM '*.ts'").unwrap();
    assert_eq!(q.alias, "call");
}

#[test]
fn keywords_are_case_insensitive_and_trailing_semicolon_ok() {
    let q = parse("select call as c from '*.ts' where c.line > 1 order by c.line desc limit 3;").unwrap();
    assert_eq!(q.order_by.map(|(_, d)| d), Some(Dir::Desc));
    assert_eq!(q.limit, Some(3));
}

#[test]
fn multiple_globs() {
    let q = parse("SELECT call FROM '*.ts', 'src/**/*.js'").unwrap();
    assert_eq!(q.from, vec!["*.ts", "src/**/*.js"]);
}

#[test]
fn field_list_with_and_without_alias_prefix() {
    let q = parse("SELECT call AS c (name, c.line, meta.path, c.meta.size) FROM '*.ts'").unwrap();
    let fields: Vec<String> = q.fields.unwrap().iter().map(|f| f.join(".")).collect();
    assert_eq!(fields, ["name", "line", "meta.path", "meta.size"]);
}

#[test]
fn field_list_star() {
    let q = parse("SELECT call AS c (*) FROM '*.ts'").unwrap();
    assert_eq!(q.fields.unwrap(), vec![vec!["*".to_owned()]]);
}

fn err(src: &str) -> String {
    parse(src).unwrap_err().to_string()
}

#[test]
fn errors_are_readable() {
    assert!(err("SELECT call FROM").contains("expected string"));
    // FROM is optional for SELECT (defaults to every file); garbage after the entity is not.
    assert_eq!(sqlang_core::parse("SELECT call").unwrap().from, vec!["*"]);
    assert!(err("SELECT call WHERE").contains("expected expression"));
    assert!(err("SELECT call FROM '*.ts").contains("unterminated string"));
    assert!(err("SELECT call FROM '*.ts' LIMIT 1.5").contains("non-negative integer"));
    assert!(err("SELECT call FROM '*.ts' LIMIT -1").contains("unexpected character '-'"));
    assert!(err("SELECT call FROM '*.ts' WHERE").contains("expected expression"));
    assert!(err("SELECT call FROM '*.ts' garbage").contains("expected end of query"));
}

#[test]
fn unknown_field_is_rejected_at_parse_time() {
    let e = err("SELECT call AS c (nme) FROM '*.ts'");
    assert!(e.contains("unknown field 'nme'"), "{e}");
    assert!(err("SELECT call AS c (name,) FROM '*.ts'").contains("expected field name"));
    assert!(err("SELECT call AS c (name FROM '*.ts'").contains("expected ',' or ')'"));
}

#[test]
fn not_precedence_sql_vs_js() {
    use sqlang_core::Expr;
    // SQL NOT wraps the comparison.
    let q = parse("SELECT call AS c FROM '*' WHERE NOT c.name = 'a'").unwrap();
    assert!(matches!(q.filter, Some(Expr::Not(inner)) if matches!(*inner, Expr::Binary(..))));
    // NOT does not swallow AND.
    let q = parse("SELECT call AS c FROM '*' WHERE NOT c.a = 1 AND c.b = 2").unwrap();
    assert!(matches!(q.filter, Some(Expr::Binary(sqlang_core::BinOp::And, ..))));
    // JS ! binds to the operand only.
    let q = parse("SELECT call AS c FROM '*' WHERE !c.a = 1").unwrap();
    assert!(matches!(q.filter, Some(Expr::Binary(..))));
}

#[test]
fn line_comments() {
    let q = parse("-- find tests\nSELECT call -- entity\nFROM '*.ts' -- glob\nLIMIT 1").unwrap();
    assert_eq!((q.entity.as_str(), q.limit), ("call", Some(1)));
}
