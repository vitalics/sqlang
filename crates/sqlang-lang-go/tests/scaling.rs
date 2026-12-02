//! Run in release mode: cargo test --release -p sqlang-lang-go --test scaling -- --ignored --nocapture

use std::hint::black_box;
use std::path::Path;
use std::time::{Duration, Instant};

use sqlang_core::Language;
use sqlang_lang_go::Go;

fn flat_calls(count: usize) -> String {
    let mut source = String::from("package demo\nfunc run() {\n");
    for i in 0..count {
        source.push_str(&format!("hit({i})\n"));
    }
    source.push_str("}\n");
    source
}

fn nested_closures(depth: usize) -> String {
    let mut source = String::from("package demo\nfunc run() {\n");
    for i in 0..depth {
        source.push_str(&format!("level{i} := func() {{\n"));
    }
    source.push_str("sink()\n");
    for i in (0..depth).rev() {
        source.push_str(&format!("}}\nlevel{i}()\n"));
    }
    source.push_str("}\n");
    source
}

fn median(source: &str) -> f64 {
    let path = Path::new("sample.go");
    black_box(Go.extract_spans(path, source).unwrap());
    let mut repeats = 1;
    while repeats < 512 {
        let start = Instant::now();
        for _ in 0..repeats {
            black_box(Go.extract_spans(path, black_box(source)).unwrap());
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
            black_box(Go.extract_spans(path, black_box(source)).unwrap());
        }
        samples.push(start.elapsed().as_secs_f64() / repeats as f64);
    }
    samples.sort_by(f64::total_cmp);
    samples[2]
}

#[test]
#[ignore = "manual scaling benchmark; run with --release --ignored --nocapture"]
fn extraction_stays_close_to_linear() {
    for (label, sizes, generate) in [
        (
            "flat calls",
            &[500, 1000, 2000, 4000][..],
            flat_calls as fn(usize) -> String,
        ),
        (
            "nested closures",
            &[32, 64, 128, 256][..],
            nested_closures as fn(usize) -> String,
        ),
    ] {
        let mut results = Vec::new();
        for &size in sizes {
            let source = generate(size);
            Go.check(Path::new("sample.go"), &source).unwrap();
            let rows = Go.extract_spans(Path::new("sample.go"), &source).unwrap();
            assert!(rows.len() >= size);
            let seconds = median(&source);
            println!(
                "{label}: {size} units, {} bytes, {:.2} ms",
                source.len(),
                seconds * 1000.0
            );
            results.push((source.len(), seconds));
        }
        let first = results.first().unwrap();
        let last = results.last().unwrap();
        let growth = (last.1 / first.1) / (last.0 as f64 / first.0 as f64);
        println!("{label}: normalized growth {growth:.2}×");
        assert!(growth < 2.0, "{label}: extraction grows too quickly");
    }
}
