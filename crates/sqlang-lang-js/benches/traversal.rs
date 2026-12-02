//! Reproducible scaling check for AST extraction and a selective query.
//! Run: cargo bench -p sqlang-lang-js --bench traversal

use std::hint::black_box;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use sqlang_core::{Language, Registry, execute};
use sqlang_lang_js::JavaScript;

fn deep_closures(depth: usize) -> String {
    let mut source = String::from("const root = () => {");
    for level in 0..depth {
        source.push_str(&format!("const level{level} = () => {{"));
    }
    source.push_str("sink('leaf');");
    for level in (0..depth).rev() {
        source.push_str(&format!("return level{level}();}};"));
    }
    source.push_str("return root;};");
    source
}

fn flat_calls(count: usize) -> String {
    let mut source = String::with_capacity(count * 12);
    for i in 0..count {
        source.push_str(&format!("hit({i});\n"));
    }
    source
}

fn flat_imports(count: usize) -> String {
    let mut source = String::with_capacity(count * 50);
    for i in 0..count {
        source.push_str(&format!(
            "import {{ item{i} as local{i} }} from './lib{i}';\n"
        ));
    }
    source
}

fn measure(mut operation: impl FnMut() -> usize) -> f64 {
    black_box(operation()); // warm up parser and filesystem
    let mut repeats = 1;
    while repeats < 512 {
        let start = Instant::now();
        for _ in 0..repeats {
            black_box(operation());
        }
        if start.elapsed() >= Duration::from_millis(20) {
            break;
        }
        repeats *= 2;
    }
    let mut samples = Vec::with_capacity(5);
    for _ in 0..5 {
        let start = Instant::now();
        for _ in 0..repeats {
            black_box(operation());
        }
        samples.push(start.elapsed().as_secs_f64() * 1_000_000.0 / repeats as f64);
    }
    samples.sort_by(f64::total_cmp);
    samples[2]
}

fn report(label: &str, results: &[(usize, usize, f64)]) {
    println!("{label}");
    println!("  units    bytes       µs/run    ns/byte");
    for &(units, bytes, micros) in results {
        println!(
            "  {units:5}  {bytes:7}  {micros:11.2}  {:9.1}",
            micros * 1000.0 / bytes as f64
        );
    }
    let first = results.first().unwrap();
    let last = results.last().unwrap();
    let normalized_growth = (last.2 / first.2) / (last.1 as f64 / first.1 as f64);
    println!("  normalized growth: {normalized_growth:.2}× (1.0× = linear in source bytes)");
    assert!(
        normalized_growth < 3.0,
        "{label}: traversal grew more than 3× faster than input size"
    );
}

fn main() {
    let dir = std::env::temp_dir().join(format!(
        "sqlang-traversal-bench-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("sample.ts");
    let registry = Registry::new().register(JavaScript);

    for (label, sizes, generate, query) in [
        (
            "nested closures",
            &[32, 64, 128, 256][..],
            deep_closures as fn(usize) -> String,
            "SELECT call AS c FROM '*.ts' WHERE c.name = 'sink' LIMIT 1",
        ),
        (
            "flat calls",
            &[500, 1000, 2000, 4000][..],
            flat_calls as fn(usize) -> String,
            "SELECT call AS c FROM '*.ts' WHERE c.name = 'missing' LIMIT 1",
        ),
        (
            "flat imports",
            &[500, 1000, 2000, 4000][..],
            flat_imports as fn(usize) -> String,
            "SELECT import AS i FROM '*.ts' WHERE i.name = 'missing' LIMIT 1",
        ),
    ] {
        let mut extraction = Vec::new();
        let mut query_times = Vec::new();
        for &size in sizes {
            let source = generate(size);
            let expected = if label == "nested closures" {
                size * 3 + 3
            } else {
                size
            };
            let nodes = JavaScript
                .extract_spans(Path::new("sample.ts"), &source)
                .unwrap();
            assert_eq!(nodes.len(), expected);
            assert!(nodes.iter().all(|node| node.text.is_empty()));
            let micros = measure(|| {
                JavaScript
                    .extract_spans(Path::new("sample.ts"), black_box(&source))
                    .unwrap()
                    .len()
            });
            extraction.push((size, source.len(), micros));

            std::fs::write(&file, &source).unwrap();
            let out = execute(query, &registry, &dir).unwrap();
            assert!(out.warnings.is_empty());
            assert_eq!(out.rows.len(), usize::from(label == "nested closures"));
            let micros = measure(|| {
                execute(black_box(query), &registry, &dir)
                    .unwrap()
                    .rows
                    .len()
            });
            query_times.push((size, source.len(), micros));
        }
        report(&format!("{label}: parse + AST traversal"), &extraction);
        report(&format!("{label}: selective uncached query"), &query_times);
    }
    std::fs::remove_dir_all(dir).unwrap();
}
