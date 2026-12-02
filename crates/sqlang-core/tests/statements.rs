//! Grammar of write statements.

use sqlang_core::{Position, Statement, parse_statement};

fn err(src: &str) -> String {
    parse_statement(src).unwrap_err().to_string()
}

#[test]
fn update_with_alias_where_limit() {
    let Statement::Update { target, sets } =
        parse_statement("UPDATE call AS c FROM 'src/**/*.ts' SET c.name = 'a', text = 'b()' WHERE c.name = 'x' LIMIT 2").unwrap()
    else {
        panic!()
    };
    assert_eq!((target.entity.as_str(), target.alias.as_str(), target.limit), ("call", "c", Some(2)));
    assert!(target.filter.is_some());
    assert_eq!(sets.iter().map(|(f, _)| f.as_str()).collect::<Vec<_>>(), ["name", "text"]);
}

#[test]
fn delete_minimal() {
    let Statement::Delete { target } = parse_statement("delete function from '*.ts'").unwrap() else { panic!() };
    assert_eq!((target.alias.as_str(), target.filter.is_none()), ("function", true));
}

#[test]
fn insert_positions() {
    let pos = |src: &str| match parse_statement(src).unwrap() {
        Statement::Insert { position, values, .. } => (position, values),
        _ => panic!(),
    };
    assert!(matches!(pos("INSERT INTO 'a.ts' VALUES ('x')").0, Position::End));
    assert!(matches!(pos("INSERT INTO 'a.ts' AT START VALUES ('x')").0, Position::Start));
    let (p, v) = pos("INSERT INTO 'a.ts' AFTER (SELECT function AS f WHERE f.name = 'g') VALUES ('x', 'y')");
    let Position::After(q) = p else { panic!() };
    assert_eq!(q.from, vec!["a.ts"], "anchor FROM defaults to the INSERT file");
    assert_eq!(v, ["x", "y"]);
    let Position::Before(q) = pos("INSERT INTO 'a.ts' BEFORE (SELECT call FROM 'b.ts') VALUES ('x')").0 else { panic!() };
    assert_eq!(q.from, vec!["b.ts"]);
}

#[test]
fn upsert() {
    let Statement::Upsert { entity, file, values } = parse_statement("UPSERT type INTO 't.ts' VALUES ('interface A {}')").unwrap()
    else {
        panic!()
    };
    assert_eq!((entity.as_str(), file.as_str(), values.len()), ("type", "t.ts", 1));
}

#[test]
fn escapes_in_strings() {
    let Statement::Insert { values, .. } = parse_statement(r"INSERT INTO 'a' VALUES ('a\nb\tc\'d\\e')").unwrap() else { panic!() };
    assert_eq!(values[0], "a\nb\tc'd\\e");
}

#[test]
fn errors() {
    assert!(err("UPDATE call FROM '*' WHERE call.name = 'x'").contains("expected SET"));
    assert!(err("UPDATE call AS c FROM '*' SET c.kind = 'x'").contains("cannot SET 'kind'"));
    assert!(err("INSERT INTO 'a' AT MIDDLE VALUES ('x')").contains("START or END"));
    assert!(err("INSERT INTO 'a' VALUES ()").contains("expected string"));
    assert!(err("UPSERT function 'a' VALUES ('x')").contains("expected INTO"));
    assert!(err("DROP TABLE x").contains("expected SELECT, EXPLAIN, UPDATE, DELETE, INSERT, UPSERT or RENAME"));
}
