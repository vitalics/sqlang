//! Reproducible scaling guard for Rust extraction.
//! Run: cargo bench -p sqlang-lang-rust --bench traversal

use std::hint::black_box;
use std::path::Path;
use std::time::{Duration, Instant};

use sqlang_core::Language;
use sqlang_lang_rust::Rust;

fn nested_closures(depth: usize) -> String {
    let mut source = String::from("fn main() { let root = || {");
    for level in 0..depth {
        source.push_str(&format!("let level{level} = || {{"));
    }
    source.push_str("sink();");
    for level in (0..depth).rev() {
        source.push_str(&format!("level{level}(); }};"));
    }
    source.push_str("root(); }; root(); }");
    source
}

fn sibling_calls(count: usize) -> String {
    let mut source = String::from("fn main() {\n");
    for i in 0..count {
        source.push_str(&format!("hit({i});\n"));
    }
    source.push_str("}\n");
    source
}

fn measure(mut operation: impl FnMut() -> usize) -> f64 {
    black_box(operation());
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
    let mut samples = Vec::new();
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

fn main() {
    for (label, sizes, generate) in [
        (
            "nested closures",
            &[32, 64, 128, 256][..],
            nested_closures as fn(usize) -> String,
        ),
        (
            "sibling calls",
            &[500, 1000, 2000, 4000][..],
            sibling_calls as fn(usize) -> String,
        ),
    ] {
        let mut results = Vec::new();
        for &size in sizes {
            let source = generate(size);
            Rust.check(Path::new("sample.rs"), &source).unwrap();
            let rows = Rust.extract_spans(Path::new("sample.rs"), &source).unwrap();
            assert!(rows.len() >= size, "{label}: expected at least {size} rows");
            let micros = measure(|| {
                Rust.extract_spans(Path::new("sample.rs"), black_box(&source))
                    .unwrap()
                    .len()
            });
            println!(
                "{label}: {size} units, {} bytes, {micros:.2} µs",
                source.len()
            );
            if label == "nested closures" {
                let mut parser = tree_sitter::Parser::new();
                parser
                    .set_language(&tree_sitter_rust::LANGUAGE.into())
                    .unwrap();
                let parse_micros = measure(|| {
                    parser
                        .parse(black_box(&source), None)
                        .unwrap()
                        .root_node()
                        .end_byte()
                });
                println!("  parser only: {parse_micros:.2} µs");
                let tree = parser.parse(&source, None).unwrap();
                let walk_micros = measure(|| {
                    let mut cursor = tree.walk();
                    let mut count = 0;
                    loop {
                        count += 1;
                        if cursor.goto_first_child() {
                            continue;
                        }
                        if cursor.goto_next_sibling() {
                            continue;
                        }
                        loop {
                            if !cursor.goto_parent() {
                                return count;
                            }
                            if cursor.goto_next_sibling() {
                                break;
                            }
                        }
                    }
                });
                println!("  cursor walk only: {walk_micros:.2} µs");
            }
            results.push((source.len(), micros));
        }
        let first = results.first().unwrap();
        let last = results.last().unwrap();
        let normalized_growth = (last.1 / first.1) / (last.0 as f64 / first.0 as f64);
        println!("{label}: normalized growth {normalized_growth:.2}×");
        assert!(
            normalized_growth < 3.0,
            "{label}: extraction grew much faster than input size"
        );
    }
}
