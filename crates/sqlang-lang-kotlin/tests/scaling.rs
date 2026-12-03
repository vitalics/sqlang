//! Manual benchmark: cargo test -p sqlang-lang-kotlin --test scaling --release -- --ignored --nocapture

use std::hint::black_box;
use std::path::Path;
use std::time::{Duration, Instant};

use sqlang_core::Language;
use sqlang_lang_kotlin::Kotlin;

fn measure(source: &str) -> f64 {
    let run = || {
        Kotlin
            .extract_spans(Path::new("Many.kt"), black_box(source))
            .unwrap()
            .len()
    };
    black_box(run());
    let mut repeats = 1;
    while repeats < 128 {
        let start = Instant::now();
        for _ in 0..repeats {
            black_box(run());
        }
        if start.elapsed() >= Duration::from_millis(20) {
            break;
        }
        repeats *= 2;
    }
    let mut samples = [0.0; 5];
    for sample in &mut samples {
        let start = Instant::now();
        for _ in 0..repeats {
            black_box(run());
        }
        *sample = start.elapsed().as_secs_f64() * 1_000.0 / repeats as f64;
    }
    samples.sort_by(f64::total_cmp);
    samples[2]
}

#[test]
#[ignore = "manual release benchmark; run with --release --ignored --nocapture"]
fn extraction_stays_close_to_linear() {
    let mut results = Vec::new();
    for count in [500usize, 1_000, 2_000, 4_000] {
        let mut source = String::from("class Many { fun run() {\n");
        for i in 0..count {
            source.push_str(&format!("sink({i})\n"));
        }
        source.push_str("} }\n");
        Kotlin.check(Path::new("Many.kt"), &source).unwrap();
        let rows = Kotlin.extract_spans(Path::new("Many.kt"), &source).unwrap();
        assert_eq!(
            rows.iter()
                .filter(|r| r.kind == "call" && r.name == "sink")
                .count(),
            count
        );
        let ms = measure(&source);
        println!(
            "{count:5} calls  {:7} bytes  {ms:8.2} ms  {:8.1} ns/byte",
            source.len(),
            ms * 1_000_000.0 / source.len() as f64
        );
        results.push((source.len(), ms));
    }
    let first = results.first().unwrap();
    let last = results.last().unwrap();
    let normalized_growth = (last.1 / first.1) / (last.0 as f64 / first.0 as f64);
    println!("normalized growth: {normalized_growth:.2}× (1.0× = linear)");
    assert!(
        normalized_growth < 3.0,
        "Kotlin extraction grew more than 3× faster than input size"
    );
}
