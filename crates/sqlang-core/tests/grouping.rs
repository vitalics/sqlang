//! End-to-end grouping semantics over a deterministic backend.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use sqlang_core::{Category, CodeNode, KindDef, Language, Registry, Value, execute};

struct Dir(PathBuf);

impl Dir {
    fn new(source: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "sqlang-grouping-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("rows.mock"), source).unwrap();
        Self(path)
    }

    fn run(&self, sql: &str) -> Result<Vec<Value>, String> {
        execute(sql, &Registry::new().register(Mock), &self.0)
            .map(|out| out.projected())
            .map_err(|e| e.to_string())
    }

    fn write(&self, source: &str) {
        std::fs::write(self.0.join("rows.mock"), source).unwrap();
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Mock;
const KINDS: &[KindDef] = &[KindDef::new("invocation", Category::Call, "mock call")];

impl Language for Mock {
    fn id(&self) -> &'static str {
        "mock"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["mock"]
    }
    fn version(&self) -> &'static str {
        "1"
    }
    fn kinds(&self) -> &'static [KindDef] {
        KINDS
    }

    fn extract(&self, path: &Path, source: &str) -> Result<Vec<CodeNode>, String> {
        Ok(source
            .lines()
            .enumerate()
            .filter(|(_, line)| !line.trim().is_empty())
            .map(|(i, line)| {
                let (name, score) = line.split_once(' ').unwrap_or((line, "null"));
                let score = score.parse::<f64>().map_or(Value::Null, Value::Num);
                CodeNode {
                    kind: "invocation",
                    category: Category::Call,
                    lang: "mock",
                    name: name.to_owned(),
                    args: vec![score],
                    generics: vec![],
                    text: line.to_owned(),
                    file: path.to_path_buf(),
                    start: 0,
                    end: line.len(),
                    name_span: None,
                    stmt_span: None,
                    line: i + 1,
                    column: 1,
                    end_line: i + 1,
                    end_column: line.len() + 1,
                    meta: BTreeMap::new(),
                    extra: BTreeMap::new(),
                }
            })
            .collect())
    }
}

fn field(row: &Value, name: &str) -> Value {
    row.get(&Value::from(name))
}

#[test]
fn grouped_aggregates_having_order_and_limit_are_exact() {
    let dir = Dir::new("alpha 10\nbeta 7\nalpha 30\nbeta null\ngamma 5\nalpha 20\n");
    let rows = dir.run("SELECT call AS c (name, count(*) AS n, count(c.args[0]) AS present, sum(c.args[0]) AS total, avg(c.args[0]) AS mean, min(c.args[0]) AS lowest, max(c.args[0]) AS highest) FROM '*.mock' GROUP BY c.name HAVING n > 1 ORDER BY total DESC LIMIT 2").unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(field(&rows[0], "name"), Value::from("alpha"));
    assert_eq!(field(&rows[0], "n"), Value::Num(3.0));
    assert_eq!(field(&rows[0], "present"), Value::Num(3.0));
    assert_eq!(field(&rows[0], "total"), Value::Num(60.0));
    assert_eq!(field(&rows[0], "mean"), Value::Num(20.0));
    assert_eq!(field(&rows[0], "lowest"), Value::Num(10.0));
    assert_eq!(field(&rows[0], "highest"), Value::Num(30.0));
    assert_eq!(field(&rows[1], "name"), Value::from("beta"));
    assert_eq!(field(&rows[1], "n"), Value::Num(2.0));
    assert_eq!(field(&rows[1], "present"), Value::Num(1.0));
    assert_eq!(field(&rows[1], "total"), Value::Num(7.0));
    assert_eq!(field(&rows[1], "mean"), Value::Num(7.0));
}

#[test]
fn aggregate_over_empty_input_has_one_row_and_null_extrema() {
    let dir = Dir::new("");
    let rows = dir.run("SELECT call AS c (count(*) AS n, sum(c.args[0]) AS total, avg(c.args[0]) AS mean, min(c.args[0]) AS least, max(c.args[0]) AS greatest) FROM '*.mock'").unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(field(&rows[0], "n"), Value::Num(0.0));
    assert_eq!(field(&rows[0], "total"), Value::Num(0.0));
    for name in ["mean", "least", "greatest"] {
        assert_eq!(field(&rows[0], name), Value::Null, "{name}");
    }
    assert!(
        dir.run("SELECT call AS c (name, count(*) AS n) FROM '*.mock' GROUP BY c.name")
            .unwrap()
            .is_empty()
    );
}

#[test]
fn grouping_keeps_first_seen_order_without_order_by() {
    let dir = Dir::new("beta 1\nalpha 2\nbeta 3\ngamma 4\n");
    let rows = dir
        .run("SELECT call AS c (name, count(*) AS n) FROM '*.mock' GROUP BY c.name")
        .unwrap();
    assert_eq!(
        rows.iter().map(|r| field(r, "name")).collect::<Vec<_>>(),
        [
            Value::from("beta"),
            Value::from("alpha"),
            Value::from("gamma")
        ]
    );
    assert_eq!(
        rows.iter().map(|r| field(r, "n")).collect::<Vec<_>>(),
        [Value::Num(2.0), Value::Num(1.0), Value::Num(1.0)]
    );
}

#[test]
fn grouping_after_join_counts_joined_tuples() {
    let dir = Dir::new("alpha 10\nbeta 20\nalpha 30\n");
    let rows = dir.run("SELECT call AS c (name, count(*) AS n) FROM '*.mock' JOIN call AS f ON c.name = f.name GROUP BY c.name ORDER BY n DESC").unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(
        (field(&rows[0], "name"), field(&rows[0], "n")),
        (Value::from("alpha"), Value::Num(4.0))
    );
    assert_eq!(
        (field(&rows[1], "name"), field(&rows[1], "n")),
        (Value::from("beta"), Value::Num(1.0))
    );
}

#[test]
fn invalid_group_projection_and_duplicate_alias_are_rejected() {
    let dir = Dir::new("alpha 1\n");
    let err = dir
        .run("SELECT call AS c (name, line, count(*) AS n) FROM '*.mock' GROUP BY c.name")
        .unwrap_err();
    assert!(
        err.contains("neither an aggregate nor in GROUP BY"),
        "{err}"
    );
    let err = dir
        .run("SELECT call AS c (count(*) AS n, sum(c.line) AS n) FROM '*.mock'")
        .unwrap_err();
    assert!(err.contains("used twice"), "{err}");
    let err = dir
        .run("SELECT call AS c (sum(*) AS n) FROM '*.mock'")
        .unwrap_err();
    assert!(err.contains("only count(*)"), "{err}");
}

fn next(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

#[test]
fn generated_groups_match_independent_reference_aggregates() {
    let dir = Dir::new("");
    let mut seed = 0xA661_2026_0012u64;
    for case in 0..128 {
        let count = (next(&mut seed) % 41) as usize;
        let mut source = String::new();
        let mut expected: BTreeMap<String, Vec<Option<f64>>> = BTreeMap::new();
        for _ in 0..count {
            let name = ["a", "b", "c", "d"][(next(&mut seed) % 4) as usize];
            let value = match next(&mut seed) % 6 {
                0 => None,
                _ => Some((next(&mut seed) % 21) as f64 - 10.0),
            };
            source.push_str(&format!(
                "{name} {}\n",
                value.map_or_else(|| "null".to_owned(), |v| v.to_string())
            ));
            expected.entry(name.to_owned()).or_default().push(value);
        }
        dir.write(&source);
        let rows = dir.run("SELECT call AS c (name, count(*) AS n, count(c.args[0]) AS present, sum(c.args[0]) AS total, avg(c.args[0]) AS mean, min(c.args[0]) AS least, max(c.args[0]) AS greatest) FROM '*.mock' GROUP BY c.name ORDER BY c.name ASC").unwrap();
        assert_eq!(rows.len(), expected.len(), "case {case}: {source}");
        for (row, (name, values)) in rows.iter().zip(&expected) {
            let present: Vec<f64> = values.iter().flatten().copied().collect();
            let sum: f64 = present.iter().sum();
            let min = present.iter().copied().reduce(f64::min);
            let max = present.iter().copied().reduce(f64::max);
            assert_eq!(
                field(row, "name"),
                Value::from(name.as_str()),
                "case {case}"
            );
            assert_eq!(
                field(row, "n"),
                Value::Num(values.len() as f64),
                "case {case}"
            );
            assert_eq!(
                field(row, "present"),
                Value::Num(present.len() as f64),
                "case {case}"
            );
            assert_eq!(field(row, "total"), Value::Num(sum), "case {case}");
            assert_eq!(
                field(row, "mean"),
                if present.is_empty() {
                    Value::Null
                } else {
                    Value::Num(sum / present.len() as f64)
                },
                "case {case}"
            );
            assert_eq!(
                field(row, "least"),
                min.map_or(Value::Null, Value::Num),
                "case {case}"
            );
            assert_eq!(
                field(row, "greatest"),
                max.map_or(Value::Null, Value::Num),
                "case {case}"
            );
        }
    }
}

#[test]
fn null_arguments_and_string_extrema_are_exact() {
    let dir = Dir::new("zeta null\nalpha null\nbeta null\n");
    let rows = dir.run("SELECT call AS c (count(c.args[0]) AS present, avg(c.args[0]) AS mean, min(c.name) AS first, max(c.name) AS last) FROM 'rows.mock'").unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(field(&rows[0], "present"), Value::Num(0.0));
    assert_eq!(field(&rows[0], "mean"), Value::Null);
    assert_eq!(field(&rows[0], "first"), Value::from("alpha"));
    assert_eq!(field(&rows[0], "last"), Value::from("zeta"));
}

#[test]
fn multiple_group_keys_and_having_on_key() {
    let dir = Dir::new("alpha 1\nalpha 2\nbeta 1\n");
    let rows = dir.run("SELECT call AS c (name, lang, count(*) AS n) FROM 'rows.mock' GROUP BY c.name, c.lang HAVING c.name != 'beta' ORDER BY n DESC").unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(field(&rows[0], "name"), Value::from("alpha"));
    assert_eq!(field(&rows[0], "lang"), Value::from("mock"));
    assert_eq!(field(&rows[0], "n"), Value::Num(2.0));
}

#[test]
fn left_join_null_side_groups_and_limit_after_aggregate() {
    let dir = Dir::new("alpha 1\nbeta 2\n");
    std::fs::write(dir.0.join("right.mock"), "alpha 3\nalpha 4\n").unwrap();
    let rows = dir.run("SELECT call AS c (name, count(*) AS n, count(f.name) AS matches) FROM 'rows.mock' LEFT JOIN call AS f IN 'right.mock' ON c.name = f.name GROUP BY c.name ORDER BY n DESC LIMIT 2").unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(
        (
            field(&rows[0], "name"),
            field(&rows[0], "n"),
            field(&rows[0], "matches")
        ),
        (Value::from("alpha"), Value::Num(2.0), Value::Num(2.0))
    );
    assert_eq!(
        (
            field(&rows[1], "name"),
            field(&rows[1], "n"),
            field(&rows[1], "matches")
        ),
        (Value::from("beta"), Value::Num(1.0), Value::Num(0.0))
    );
}

#[test]
fn arithmetic_precedence_nulls_and_string_addition() {
    let dir = Dir::new("alpha 1\n");
    for expression in [
        "1 + 2 * 3 = 7",
        "(1 + 2) * 3 = 9",
        "-2 * 3 = -6",
        "1 / 0 IS NULL",
        "'ab' + 'cd' = 'abcd'",
        "1 + 'a' IS NULL",
    ] {
        let sql = format!("SELECT call AS c FROM 'rows.mock' WHERE {expression}");
        let rows = dir
            .run(&sql)
            .unwrap_or_else(|e| panic!("{expression}: {e}"));
        assert_eq!(rows.len(), 1, "{expression}: {rows:?}");
    }
}

#[test]
fn join_text_predicates_match_equivalent_nested_loop_and_unpushed_filter() {
    let dir = Dir::new("alpha call-target\nbeta call-target\nalpha other\n");
    std::fs::write(
        dir.0.join("right.mock"),
        "alpha return-value\nbeta throw-value\n",
    )
    .unwrap();
    let optimized = dir.run("SELECT call AS c FROM 'rows.mock' JOIN call AS f IN 'right.mock' ON c.name = f.name AND f.text LIKE '%return%' WHERE c.text LIKE '%target%' ORDER BY c.line ASC").unwrap();
    let reference = dir.run("SELECT call AS c FROM 'rows.mock' JOIN call AS f IN 'right.mock' ON c.name LIKE f.name WHERE (f.text LIKE '%return%' OR c.name = 'never') AND c.text LIKE '%target%' ORDER BY c.line ASC").unwrap();
    assert_eq!(optimized, reference);
    assert_eq!(optimized.len(), 1);
}
