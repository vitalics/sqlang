//! Persistent extraction cache, modeled on `eslint --cache`.
//!
//! One binary file (default `.sqlangcache`) maps each scanned file to the rows
//! its backend produced. On the next run a file whose fingerprint is
//! unchanged skips parsing: rows come from the cache and `text` is sliced
//! from the current source by byte offsets (text itself is not stored, so
//! the cache stays small).

use std::collections::{BTreeMap, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use crate::language::Language;
use crate::node::{CodeNode, Value};

/// Bump when the cache layout or `CodeNode` semantics change.
const FORMAT: u32 = 3;

pub const DEFAULT_LOCATION: &str = ".sqlangcache";

/// How a file is judged unchanged (same names as ESLint's `--cache-strategy`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Strategy {
    /// mtime + size. Fast: no read needed to decide. Misses edits that keep
    /// both (rare), and treats a `touch`ed file as changed.
    #[default]
    Metadata,
    /// Hash of the content. Survives `git checkout` / `touch`, costs a read.
    Content,
}

impl Strategy {
    pub fn parse(s: &str) -> Option<Strategy> {
        match s {
            "metadata" => Some(Strategy::Metadata),
            "content" => Some(Strategy::Content),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Fingerprint {
    size: u64,
    mtime_ns: u128,
    /// Only for `Strategy::Content`.
    hash: Option<u64>,
}

/// `CodeNode` without `text` / `file` / `meta`, and with owned strings for
/// the `&'static` fields (restored from the backend's declared kinds).
#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedNode {
    kind: String,
    name: String,
    args: Vec<CachedValue>,
    generics: Vec<String>,
    start: usize,
    end: usize,
    name_span: Option<(usize, usize)>,
    stmt_span: Option<(usize, usize)>,
    line: usize,
    column: usize,
    end_line: usize,
    end_column: usize,
    extra: BTreeMap<String, CachedValue>,
}

/// A tagged representation because postcard cannot decode untagged `Value`.
#[derive(Debug, Clone, Serialize, Deserialize)]
enum CachedValue {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    List(Vec<CachedValue>),
    Map(BTreeMap<String, CachedValue>),
}

impl From<&Value> for CachedValue {
    fn from(v: &Value) -> Self {
        match v {
            Value::Null => Self::Null,
            Value::Bool(v) => Self::Bool(*v),
            Value::Num(v) => Self::Num(*v),
            Value::Str(v) => Self::Str(v.clone()),
            Value::List(v) => Self::List(v.iter().map(Self::from).collect()),
            Value::Map(v) => Self::Map(v.iter().map(|(k, v)| (k.clone(), Self::from(v))).collect()),
        }
    }
}

impl From<&CachedValue> for Value {
    fn from(v: &CachedValue) -> Self {
        match v {
            CachedValue::Null => Self::Null,
            CachedValue::Bool(v) => Self::Bool(*v),
            CachedValue::Num(v) => Self::Num(*v),
            CachedValue::Str(v) => Self::Str(v.clone()),
            CachedValue::List(v) => Self::List(v.iter().map(Self::from).collect()),
            CachedValue::Map(v) => Self::Map(v.iter().map(|(k, v)| (k.clone(), Self::from(v))).collect()),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Entry {
    /// `<lang id>@<backend version>`; a backend upgrade invalidates its files.
    backend: String,
    fingerprint: Fingerprint,
    nodes: Vec<CachedNode>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct CacheFile {
    format: u32,
    strategy: Strategy,
    files: HashMap<PathBuf, Entry>,
}

/// Thread-safe cache shared by the parallel scan.
#[derive(Debug)]
pub struct Cache {
    location: PathBuf,
    strategy: Strategy,
    files: RwLock<HashMap<PathBuf, Entry>>,
    dirty: AtomicBool,
    hits: std::sync::atomic::AtomicUsize,
    misses: std::sync::atomic::AtomicUsize,
}

/// Hit / miss counters for one or more runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Stats {
    pub hits: usize,
    pub misses: usize,
}

impl Cache {
    /// Restore metadata-cache rows before opening the source file.
    pub(crate) fn lookup_metadata(
        &self,
        lang: &dyn Language,
        file: &Path,
        md: &std::fs::Metadata,
        name_eq: Option<&str>,
    ) -> Option<Vec<CodeNode>> {
        if self.strategy != Strategy::Metadata { return None; }
        let fp = self.fingerprint(md, None);
        let backend = format!("{}@{}", lang.id(), lang.version());
        let files = self.files.read().unwrap();
        let entry = files.get(file)?;
        if entry.fingerprint != fp || entry.backend != backend { return None; }
        let selected: Vec<_> = entry.nodes.iter()
            .filter(|n| name_eq.is_none_or(|name| n.name == name))
            .cloned()
            .collect();
        let nodes = restore(lang, file, None, md.len(), &selected)?;
        self.hits.fetch_add(1, Ordering::Relaxed);
        Some(nodes)
    }
    /// Load `location` if it exists and matches format and strategy;
    /// otherwise start empty. A corrupt file is ignored, never an error.
    pub fn load(location: impl Into<PathBuf>, strategy: Strategy) -> Cache {
        let location = location.into();
        let files = std::fs::read(&location)
            .ok()
            .and_then(|b| postcard::from_bytes::<CacheFile>(&b).ok())
            .filter(|c| c.format == FORMAT && c.strategy == strategy)
            .map(|c| c.files)
            .unwrap_or_default();
        Cache {
            location,
            strategy,
            files: RwLock::new(files),
            dirty: AtomicBool::new(false),
            hits: Default::default(),
            misses: Default::default(),
        }
    }

    pub fn location(&self) -> &Path {
        &self.location
    }

    pub fn len(&self) -> usize {
        self.files.read().unwrap().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn stats(&self) -> Stats {
        Stats { hits: self.hits.load(Ordering::Relaxed), misses: self.misses.load(Ordering::Relaxed) }
    }

    /// Write to disk if anything changed. Drops entries for deleted files.
    /// Atomic: writes a temp file, then renames.
    pub fn save(&self) -> std::io::Result<()> {
        if !self.dirty.swap(false, Ordering::AcqRel) {
            return Ok(());
        }
        let mut files = self.files.write().unwrap();
        files.retain(|p, _| p.exists());
        let file = CacheFile { format: FORMAT, strategy: self.strategy, files: std::mem::take(&mut files) };
        let bytes = postcard::to_allocvec(&file).map_err(std::io::Error::other);
        *files = file.files;
        if let Some(dir) = self.location.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = self.location.with_extension("tmp");
        std::fs::write(&tmp, bytes?)?;
        std::fs::rename(&tmp, &self.location)
    }

    fn fingerprint(&self, md: &std::fs::Metadata, source: Option<&str>) -> Fingerprint {
        match (self.strategy, source) {
            // Content: size + hash only, so `touch` / checkout keep the entry.
            (Strategy::Content, Some(src)) => {
                let mut h = DefaultHasher::new();
                src.hash(&mut h);
                Fingerprint { size: md.len(), mtime_ns: 0, hash: Some(h.finish()) }
            }
            _ => {
                let mtime_ns = md
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_nanos());
                Fingerprint { size: md.len(), mtime_ns, hash: None }
            }
        }
    }

    /// Rows for `file`: from cache if its fingerprint matches, otherwise by
    /// running `lang.extract_spans` and storing the result.
    pub(crate) fn extract(
        &self,
        lang: &dyn Language,
        file: &Path,
        md: &std::fs::Metadata,
        source: &str,
    ) -> Result<Vec<CodeNode>, String> {
        let fp = match self.strategy {
            Strategy::Metadata => self.fingerprint(md, None),
            Strategy::Content => self.fingerprint(md, Some(source)),
        };
        let backend = format!("{}@{}", lang.id(), lang.version());

        if let Some(entry) = self.files.read().unwrap().get(file)
            && entry.fingerprint == fp
            && entry.backend == backend
            && let Some(nodes) = restore(lang, file, Some(source), md.len(), &entry.nodes)
        {
            self.hits.fetch_add(1, Ordering::Relaxed);
            return Ok(nodes);
        }

        self.misses.fetch_add(1, Ordering::Relaxed);
        let nodes = lang.extract_spans(file, source)?;
        let cached = nodes.iter().map(to_cached).collect();
        self.files.write().unwrap().insert(file.to_path_buf(), Entry { backend, fingerprint: fp, nodes: cached });
        self.dirty.store(true, Ordering::Release);
        Ok(nodes)
    }
}

fn to_cached(n: &CodeNode) -> CachedNode {
    CachedNode {
        kind: n.kind.to_owned(),
        name: n.name.clone(),
        args: n.args.iter().map(CachedValue::from).collect(),
        generics: n.generics.clone(),
        start: n.start,
        end: n.end,
        name_span: n.name_span,
        stmt_span: n.stmt_span,
        line: n.line,
        column: n.column,
        end_line: n.end_line,
        end_column: n.end_column,
        extra: n.extra.iter().map(|(k, v)| (k.clone(), CachedValue::from(v))).collect(),
    }
}

/// `None` if anything does not fit (unknown kind, offsets out of range):
/// the caller then re-parses instead of returning wrong data.
fn restore(lang: &dyn Language, file: &Path, source: Option<&str>, size: u64, nodes: &[CachedNode]) -> Option<Vec<CodeNode>> {
    nodes
        .iter()
        .map(|c| {
            let def = lang.kinds().iter().find(|k| k.name == c.kind)?;
            if c.start > c.end || c.end as u64 > size { return None; }
            if let Some(source) = source { source.get(c.start..c.end)?; }
            Some(CodeNode {
                kind: def.name,
                category: def.category,
                lang: lang.id(),
                name: c.name.clone(),
                args: c.args.iter().map(Value::from).collect(),
                generics: c.generics.clone(),
                text: String::new(),
                file: file.to_path_buf(),
                start: c.start,
                end: c.end,
                name_span: c.name_span,
                stmt_span: c.stmt_span,
                line: c.line,
                column: c.column,
                end_line: c.end_line,
                end_column: c.end_column,
                meta: BTreeMap::new(),
                extra: c.extra.iter().map(|(k, v)| (k.clone(), Value::from(v))).collect(),
            })
        })
        .collect()
}
