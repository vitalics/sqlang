//! Extraction cache: hits skip parsing, any change re-parses, the file on disk
//! survives restarts, and a bad cache never breaks a query.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use sqlang_core::{Cache, CacheStrategy, Category, CodeNode, KindDef, Language, Options, Registry, execute_with};

const KINDS: &[KindDef] = &[KindDef::new("line", Category::Call, "one row per line")];

/// One row per non-empty line, with real byte offsets. Counts `extract` calls.
struct Counting {
    calls: Arc<AtomicUsize>,
    version: &'static str,
}

impl Language for Counting {
    fn id(&self) -> &'static str {
        "count"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["cnt"]
    }
    fn version(&self) -> &'static str {
        self.version
    }
    fn kinds(&self) -> &'static [KindDef] {
        KINDS
    }
    fn extract(&self, path: &Path, source: &str) -> Result<Vec<CodeNode>, String> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let mut out = Vec::new();
        let mut offset = 0;
        for (i, line) in source.split('\n').enumerate() {
            if !line.is_empty() {
                out.push(CodeNode {
                    kind: "line",
                    category: Category::Call,
                    lang: "count",
                    name: line.into(),
                    args: vec![],
                    generics: vec![],
                    text: line.into(),
                    file: path.into(),
                    start: offset,
                    end: offset + line.len(),
                    name_span: None,
                    stmt_span: None,
                    line: i + 1,
                    column: 1,
                    end_line: i + 1,
                    end_column: line.chars().count() + 1,
                    meta: BTreeMap::new(),
                    extra: BTreeMap::new(),
                });
            }
            offset += line.len() + 1;
        }
        Ok(out)
    }
}

struct Env {
    dir: PathBuf,
    calls: Arc<AtomicUsize>,
}

impl Env {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "sqlang-cache-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&dir).unwrap();
        Env { dir, calls: Arc::default() }
    }

    fn write(&self, name: &str, src: &str) {
        std::fs::write(self.dir.join(name), src).unwrap();
    }

    fn cache_path(&self) -> PathBuf {
        self.dir.join(".sqlangcache")
    }

    fn registry(&self, version: &'static str) -> Registry {
        Registry::new().register(Counting { calls: self.calls.clone(), version })
    }

    /// Run a query, return row names and how many files were parsed.
    fn run(&self, cache: &Cache) -> (Vec<String>, usize) {
        self.run_v(cache, "1")
    }

    fn run_v(&self, cache: &Cache, version: &'static str) -> (Vec<String>, usize) {
        let before = self.calls.load(Ordering::SeqCst);
        let opts = Options::new(&self.dir).cache(cache);
        let out = execute_with("SELECT call AS c FROM '*.cnt'", &self.registry(version), &opts).unwrap();
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
        for r in &out.rows {
            assert_eq!(r.text, r.name, "text restored from offsets");
        }
        let names = out.rows.iter().map(|r| r.name.clone()).collect();
        (names, self.calls.load(Ordering::SeqCst) - before)
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn set_mtime(path: &Path, t: SystemTime) {
    std::fs::File::options().write(true).open(path).unwrap().set_modified(t).unwrap();
}

#[test]
fn second_run_hits_and_returns_identical_rows() {
    let e = Env::new();
    e.write("a.cnt", "alpha\nbeta");
    e.write("b.cnt", "gamma");
    let cache = Cache::load(e.cache_path(), CacheStrategy::Metadata);

    let (cold, parsed) = e.run(&cache);
    assert_eq!(parsed, 2);
    let (warm, parsed) = e.run(&cache);
    assert_eq!(parsed, 0, "no file parsed on a warm run");
    assert_eq!(warm, cold);
    assert_eq!(cache.stats().hits, 2);
}

#[test]
fn only_changed_file_is_reparsed() {
    let e = Env::new();
    e.write("a.cnt", "alpha");
    e.write("b.cnt", "beta");
    let cache = Cache::load(e.cache_path(), CacheStrategy::Metadata);
    e.run(&cache);

    e.write("b.cnt", "beta\nnew line");
    let (rows, parsed) = e.run(&cache);
    assert_eq!(parsed, 1);
    assert_eq!(rows, ["alpha", "beta", "new line"]);
}

#[test]
fn persists_across_restarts() {
    let e = Env::new();
    e.write("a.cnt", "alpha");
    let cache = Cache::load(e.cache_path(), CacheStrategy::Metadata);
    e.run(&cache);
    cache.save().unwrap();
    assert!(e.cache_path().exists());

    let reloaded = Cache::load(e.cache_path(), CacheStrategy::Metadata);
    assert_eq!(reloaded.len(), 1);
    let (rows, parsed) = e.run(&reloaded);
    assert_eq!((rows, parsed), (vec!["alpha".to_owned()], 0));
}

#[test]
fn metadata_strategy_reparses_touched_file_content_strategy_does_not() {
    let e = Env::new();
    e.write("a.cnt", "alpha");
    let later = SystemTime::now() + Duration::from_secs(60);

    let meta = Cache::load(e.dir.join("m"), CacheStrategy::Metadata);
    let content = Cache::load(e.dir.join("c"), CacheStrategy::Content);
    e.run(&meta);
    e.run(&content);

    set_mtime(&e.dir.join("a.cnt"), later);
    assert_eq!(e.run(&meta).1, 1, "metadata: new mtime = changed");
    assert_eq!(e.run(&content).1, 0, "content: same bytes = unchanged");
}

#[test]
fn content_strategy_catches_same_size_same_mtime_edit() {
    let e = Env::new();
    e.write("a.cnt", "alpha");
    let t = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    set_mtime(&e.dir.join("a.cnt"), t);
    let cache = Cache::load(e.cache_path(), CacheStrategy::Content);
    e.run(&cache);

    e.write("a.cnt", "omega"); // same length
    set_mtime(&e.dir.join("a.cnt"), t);
    let (rows, parsed) = e.run(&cache);
    assert_eq!((rows, parsed), (vec!["omega".to_owned()], 1));
}

#[test]
fn backend_version_change_invalidates() {
    let e = Env::new();
    e.write("a.cnt", "alpha");
    let cache = Cache::load(e.cache_path(), CacheStrategy::Metadata);
    e.run_v(&cache, "1");
    assert_eq!(e.run_v(&cache, "2").1, 1);
    assert_eq!(e.run_v(&cache, "2").1, 0);
}

#[test]
fn strategy_change_starts_fresh() {
    let e = Env::new();
    e.write("a.cnt", "alpha");
    let cache = Cache::load(e.cache_path(), CacheStrategy::Metadata);
    e.run(&cache);
    cache.save().unwrap();
    assert!(Cache::load(e.cache_path(), CacheStrategy::Content).is_empty());
}

#[test]
fn corrupt_cache_file_is_ignored() {
    let e = Env::new();
    e.write("a.cnt", "alpha");
    std::fs::write(e.cache_path(), "{not json").unwrap();
    let cache = Cache::load(e.cache_path(), CacheStrategy::Metadata);
    assert!(cache.is_empty());
    assert_eq!(e.run(&cache).0, ["alpha"]);
    cache.save().unwrap();
    assert_eq!(Cache::load(e.cache_path(), CacheStrategy::Metadata).len(), 1, "overwritten with a valid cache");
}

#[test]
fn deleted_files_are_pruned_on_save() {
    let e = Env::new();
    e.write("a.cnt", "alpha");
    e.write("b.cnt", "beta");
    let cache = Cache::load(e.cache_path(), CacheStrategy::Metadata);
    e.run(&cache);
    std::fs::remove_file(e.dir.join("b.cnt")).unwrap();
    cache.save().unwrap();
    assert_eq!(Cache::load(e.cache_path(), CacheStrategy::Metadata).len(), 1);
}

#[test]
fn save_without_changes_does_not_write() {
    let e = Env::new();
    let cache = Cache::load(e.cache_path(), CacheStrategy::Metadata);
    cache.save().unwrap();
    assert!(!e.cache_path().exists());
}

#[test]
fn cache_file_has_no_source_text() {
    let e = Env::new();
    e.write("a.cnt", "SECRET_SOURCE_TEXT_123");
    let cache = Cache::load(e.cache_path(), CacheStrategy::Metadata);
    e.run(&cache);
    cache.save().unwrap();
    let raw = std::fs::read(e.cache_path()).unwrap();
    // `name` is stored (it is a field), but `text` is not duplicated.
    assert_eq!(raw.windows(b"SECRET_SOURCE_TEXT_123".len()).filter(|w| *w == b"SECRET_SOURCE_TEXT_123").count(), 1);
}

#[test]
fn cached_exact_name_filter_restores_only_matching_rows() {
    let e = Env::new();
    e.write("a.cnt", "alpha\nbeta");
    let cache = Cache::load(e.cache_path(), CacheStrategy::Metadata);
    e.run(&cache);
    let registry = e.registry("1");
    let opts = Options::new(&e.dir).cache(&cache);
    for sql in [
        "SELECT call AS c FROM '*.cnt' WHERE c.name = 'beta'",
        "SELECT call AS c FROM '*.cnt' WHERE 'beta' = c.name",
    ] {
        let out = execute_with(sql, &registry, &opts).unwrap();
        assert_eq!(out.rows.len(), 1);
        assert_eq!(out.rows[0].name, "beta");
        assert_eq!(out.rows[0].text, "beta");
    }
    assert_eq!(cache.stats().hits, 2);
}
