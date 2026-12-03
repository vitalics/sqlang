//! Manual benchmark: cargo test -p sqlang-cli --test group_scaling --release -- --ignored --nocapture

use std::hint::black_box;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use sqlang_core::{Registry, Value, execute};
use sqlang_lang_js::JavaScript;

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "sqlang-group-scale-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn measure(mut operation: impl FnMut() -> usize) -> f64 {
    black_box(operation());
    let mut repeats = 1;
    while repeats < 128 {
        let start = Instant::now();
        for _ in 0..repeats {
            black_box(operation());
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
            black_box(operation());
        }
        *sample = start.elapsed().as_secs_f64() * 1_000.0 / repeats as f64;
    }
    samples.sort_by(f64::total_cmp);
    samples[2]
}

#[test]
#[ignore = "manual release benchmark; run with --release --ignored --nocapture"]
fn grouping_query_stays_near_linear_as_source_grows() {
    let dir = Dir::new();
    let registry = Registry::new().register(JavaScript);
    let query = "SELECT call AS c (name, count(*) AS n) FROM '*.ts' GROUP BY c.name ORDER BY n DESC LIMIT 5";
    let mut results = Vec::new();
    for count in [1_000usize, 2_000, 4_000, 8_000] {
        let mut source = String::with_capacity(count * 20);
        for i in 0..count {
            source.push_str(&format!("bucket_{}({i});\n", i % 32));
        }
        std::fs::write(dir.0.join("calls.ts"), &source).unwrap();
        let out = execute(query, &registry, &dir.0).unwrap();
        assert_eq!(out.projected().len(), 5);
        assert_eq!(
            out.projected()[0].get(&Value::from("n")),
            Value::Num(count.div_ceil(32) as f64)
        );
        let ms = measure(|| {
            execute(black_box(query), &registry, &dir.0)
                .unwrap()
                .projected()
                .len()
        });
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
        "grouping grew more than 3× faster than input size"
    );
}
