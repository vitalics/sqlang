//! Deterministic generated cases for EXPLAIN and EXPLAIN ANALYZE.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use sqlang_core::{Options, Registry, Statement, execute, parse_statement};
use sqlang_lang_js::JavaScript;

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "sqlang-explain-props-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        std::fs::write(
            path.join("one.ts"),
            "export function alpha() {}\nalpha();\nmissing();\n",
        )
        .unwrap();
        std::fs::write(
            path.join("two.ts"),
            "export function beta() {}\nbeta();\nalpha();\n",
        )
        .unwrap();
        Self(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn next(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

#[test]
fn generated_analyze_counts_match_select_results() {
    let dir = Dir::new();
    let registry = Registry::new().register(JavaScript);
    let entities = ["function", "call", "*"];
    let predicates = [
        "x.name = 'alpha'",
        "x.name IN ('alpha', 'beta')",
        "x.name != 'missing'",
        "x.name LIKE 'a%'",
        "x.line >= 1 AND x.name != 'none'",
        "x.name = 'absent' OR x.name = 'beta'",
    ];
    let globs = ["'*.ts'", "'one.ts'", "'two.ts'"];
    let limits = ["", " LIMIT 1", " ORDER BY x.line DESC LIMIT 2"];
    let mut seed = 0x5EED_2026_0012u64;
    for case in 0..96 {
        let entity = entities[(next(&mut seed) as usize) % entities.len()];
        let filter = predicates[(next(&mut seed) as usize) % predicates.len()];
        let glob = globs[(next(&mut seed) as usize) % globs.len()];
        let limit = limits[(next(&mut seed) as usize) % limits.len()];
        let select = format!("SELECT {entity} AS x FROM {glob} WHERE {filter}{limit}");
        let expected = execute(&select, &registry, &dir.0)
            .unwrap_or_else(|e| panic!("case {case}: {select}: {e}"));
        let Statement::Explain { query, analyze } =
            parse_statement(&format!("EXPLAIN ANALYZE {select}")).unwrap()
        else {
            panic!("case {case}: EXPLAIN ANALYZE did not parse as EXPLAIN");
        };
        assert!(analyze);
        let report =
            sqlang_core::explain(&query, analyze, &registry, &Options::new(&dir.0)).unwrap();
        assert!(
            report.contains(&format!("→ {} returned", expected.len())),
            "case {case}: {select}\n{report}"
        );
        assert!(report.contains("actual:"), "case {case}: {report}");
        assert!(report.contains("time:      walk"), "case {case}: {report}");

        let Statement::Explain { query, analyze } =
            parse_statement(&format!("EXPLAIN {select}")).unwrap()
        else {
            panic!("case {case}: EXPLAIN did not parse as EXPLAIN");
        };
        assert!(!analyze);
        let plan = sqlang_core::explain(&query, analyze, &registry, &Options::new(&dir.0)).unwrap();
        assert!(
            plan.starts_with(&format!("SELECT {entity} AS x\n")),
            "case {case}: {plan}"
        );
        assert!(!plan.contains("actual:"), "case {case}: {plan}");
    }
}

#[test]
fn analyze_join_reports_strategy_and_same_cardinality_as_select() {
    let dir = Dir::new();
    let registry = Registry::new().register(JavaScript);
    for (join, strategy) in [
        ("LEFT JOIN function AS f ON c.name = f.name", "hash join"),
        ("JOIN function AS f ON c.name LIKE f.name", "nested loop"),
    ] {
        let select = format!("SELECT call AS c FROM '*.ts' {join}");
        let expected = execute(&select, &registry, &dir.0).unwrap().len();
        let Statement::Explain { query, analyze } =
            parse_statement(&format!("EXPLAIN ANALYZE {select}")).unwrap()
        else {
            panic!("not EXPLAIN: {select}");
        };
        let report =
            sqlang_core::explain(&query, analyze, &registry, &Options::new(&dir.0)).unwrap();
        assert!(report.contains(strategy), "{report}");
        assert!(
            report.contains(&format!("→ {expected} returned")),
            "{report}"
        );
        assert!(
            report.contains("actual (all join sides together):"),
            "{report}"
        );
    }
}
