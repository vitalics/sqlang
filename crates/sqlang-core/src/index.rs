//! Persistent name index (`sqlang index` → `.sqlangindex`).
//!
//! For every source file: a fingerprint (size + mtime + backend version) and
//! the set of `name` / `extra.method` values of its rows, stored inverted
//! (name → files). A query with `WHERE x.name = 'n'` (or `IN (...)`, or
//! `x.extra.method = 'n'`) then skips every file whose fingerprint is
//! unchanged and that does not contain `n`, **without reading it**: a `stat`
//! instead of a read + substring scan.
//!
//! Correctness never depends on freshness: a changed, new or re-versioned
//! file is simply scanned as usual.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Instant, UNIX_EPOCH};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::{Error, Language, Registry, Value};

/// Bump when the file layout or what counts as a key changes.
const FORMAT: u32 = 1;

pub const DEFAULT_LOCATION: &str = ".sqlangindex";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct FileEntry {
    path: String,
    size: u64,
    mtime_ns: u128,
    /// `<lang id>@<version>`: a backend upgrade invalidates the entry.
    backend: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct IndexFile {
    format: u32,
    files: Vec<FileEntry>,
    /// (key, file ids), sorted by key.
    postings: Vec<(String, Vec<u32>)>,
}

/// A file parsed during a query whose index entry was missing or stale.
#[derive(Debug)]
struct Update {
    rel: PathBuf,
    size: u64,
    mtime_ns: u128,
    backend: String,
    keys: HashSet<String>,
}

#[derive(Debug, Default)]
pub struct NameIndex {
    files: HashMap<PathBuf, (u32, u64, u128, String)>,
    postings: HashMap<String, Vec<u32>>,
    /// Filled while queries run (files are scanned in parallel); written by
    /// [`NameIndex::save_updates`], so the index keeps itself fresh.
    pending: std::sync::Mutex<Vec<Update>>,
}

/// What `build` did.
#[derive(Debug, Clone, Copy, Default)]
pub struct BuildStats {
    pub files: usize,
    pub keys: usize,
    pub failed: usize,
    pub ms: f64,
}

fn mtime_ns(md: &std::fs::Metadata) -> u128 {
    md.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos())
}

fn backend(lang: &dyn Language) -> String {
    format!("{}@{}", lang.id(), lang.version())
}

/// Index keys of one row: its name and, for member calls, the method.
fn keys_of(node: &crate::CodeNode, out: &mut HashSet<String>) {
    if !node.name.starts_with('<') {
        out.insert(node.name.clone());
    }
    if let Some(Value::Str(m)) = node.extra.get("method") {
        out.insert(m.clone());
    }
}

impl NameIndex {
    /// Parse every file a backend owns under `cwd` (respecting .gitignore).
    /// Files that fail to parse are left out, so queries scan them as usual.
    pub fn build(cwd: &Path, registry: &Registry) -> (NameIndex, BuildStats) {
        let t0 = Instant::now();
        let (walked, _) = crate::walk::files(cwd, &["*".to_owned()], None);
        let mut files: Vec<PathBuf> = walked.into_iter().filter(|p| registry.for_path(p).is_some()).collect();
        files.sort();
        let per_file: Vec<Option<(FileEntry, HashSet<String>)>> = files
            .par_iter()
            .map(|f| {
                let lang = registry.for_path(f)?;
                let md = std::fs::metadata(f).ok()?;
                let src = std::fs::read_to_string(f).ok()?;
                let nodes = lang.extract_spans(f, &src).ok()?;
                let mut keys = HashSet::new();
                for n in &nodes {
                    keys_of(n, &mut keys);
                }
                let rel = f.strip_prefix(cwd).unwrap_or(f).to_string_lossy().into_owned();
                Some((FileEntry { path: rel, size: md.len(), mtime_ns: mtime_ns(&md), backend: backend(lang) }, keys))
            })
            .collect();
        let mut ix = NameIndex::default();
        let mut failed = 0;
        for item in per_file {
            let Some((entry, keys)) = item else {
                failed += 1;
                continue;
            };
            let id = ix.files.len() as u32;
            for k in keys {
                ix.postings.entry(k).or_default().push(id);
            }
            ix.files.insert(PathBuf::from(&entry.path), (id, entry.size, entry.mtime_ns, entry.backend));
        }
        let stats = BuildStats { files: ix.files.len(), keys: ix.postings.len(), failed, ms: t0.elapsed().as_secs_f64() * 1000.0 };
        (ix, stats)
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub fn save(&self, path: &Path) -> Result<(), Error> {
        let mut files: Vec<_> = self.files.iter().collect();
        files.sort_by_key(|(_, (id, ..))| *id);
        // Ids are dense on disk (load numbers files by position): renumber,
        // and drop postings of ids that no longer belong to a file.
        let remap: HashMap<u32, u32> = files.iter().enumerate().map(|(i, (_, (id, ..)))| (*id, i as u32)).collect();
        let mut postings: Vec<(String, Vec<u32>)> = self
            .postings
            .iter()
            .filter_map(|(k, v)| {
                let mut ids: Vec<u32> = v.iter().filter_map(|id| remap.get(id).copied()).collect();
                ids.sort_unstable();
                ids.dedup();
                (!ids.is_empty()).then(|| (k.clone(), ids))
            })
            .collect();
        postings.sort();
        let file = IndexFile {
            format: FORMAT,
            files: files
                .into_iter()
                .map(|(p, (_, size, mtime_ns, backend))| FileEntry {
                    path: p.to_string_lossy().into_owned(),
                    size: *size,
                    mtime_ns: *mtime_ns,
                    backend: backend.clone(),
                })
                .collect(),
            postings,
        };
        let bytes = postcard::to_allocvec(&file).map_err(|e| Error::Edit(format!("index: {e}")))?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| Error::Edit(format!("{}: {e}", dir.display())))?;
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, bytes)
            .and_then(|_| std::fs::rename(&tmp, path))
            .map_err(|e| Error::Edit(format!("{}: {e}", path.display())))
    }

    /// A missing, corrupt or old-format file is an error with a fix in it.
    pub fn load(path: &Path) -> Result<NameIndex, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e} (build it with `sqlang index`)", path.display()))?;
        let file: IndexFile = postcard::from_bytes(&bytes)
            .map_err(|_| format!("{}: not a sqlang index (rebuild with `sqlang index`)", path.display()))?;
        if file.format != FORMAT {
            return Err(format!("{}: index format {} is outdated; rebuild with `sqlang index`", path.display(), file.format));
        }
        let files = file
            .files
            .into_iter()
            .enumerate()
            .map(|(i, e)| (PathBuf::from(e.path), (i as u32, e.size, e.mtime_ns, e.backend)))
            .collect();
        Ok(NameIndex { files, postings: file.postings.into_iter().collect(), pending: Default::default() })
    }

    fn is_fresh(&self, rel: &Path, md: &std::fs::Metadata, lang: &dyn Language) -> bool {
        self.files.get(rel).is_some_and(|(_, size, mtime, be)| *size == md.len() && *mtime == mtime_ns(md) && *be == backend(lang))
    }

    /// Remember the names of a file a query had to parse because its entry
    /// was missing or stale. Cheap for fresh files (one map lookup).
    pub(crate) fn record(&self, rel: &Path, md: &std::fs::Metadata, lang: &dyn Language, nodes: &[crate::CodeNode]) {
        if self.is_fresh(rel, md, lang) {
            return;
        }
        let mut keys = HashSet::new();
        for n in nodes {
            keys_of(n, &mut keys);
        }
        let u = Update { rel: rel.to_path_buf(), size: md.len(), mtime_ns: mtime_ns(md), backend: backend(lang), keys };
        self.pending.lock().unwrap().push(u);
    }

    /// Files waiting to be written by [`NameIndex::save_updates`].
    pub fn pending(&self) -> usize {
        self.pending.lock().unwrap().len()
    }

    /// Merge the files re-parsed by queries into the index, drop entries of
    /// deleted files (under `root`), and write it. Returns how many files were
    /// updated; 0 means nothing changed and nothing was written.
    pub fn save_updates(&self, path: &Path, root: &Path) -> Result<usize, Error> {
        let updates: Vec<Update> = std::mem::take(&mut *self.pending.lock().unwrap());
        if updates.is_empty() {
            return Ok(0);
        }
        let mut files = self.files.clone();
        let mut postings = self.postings.clone();
        let mut next = files.values().map(|(id, ..)| id + 1).max().unwrap_or(0);
        let mut seen = HashSet::new();
        for u in updates.into_iter().rev() {
            // Several queries may re-parse the same file: the latest wins.
            if !seen.insert(u.rel.clone()) {
                continue;
            }
            for k in u.keys {
                postings.entry(k).or_default().push(next);
            }
            files.insert(u.rel, (next, u.size, u.mtime_ns, u.backend));
            next += 1;
        }
        files.retain(|rel, _| root.join(rel).exists());
        let n = seen.len();
        NameIndex { files, postings, pending: Default::default() }.save(path)?;
        Ok(n)
    }

    /// Ids of files that contain any of `needles`.
    pub(crate) fn candidates(&self, needles: &[String]) -> HashSet<u32> {
        needles.iter().filter_map(|n| self.postings.get(n)).flatten().copied().collect()
    }

    /// `true` when `rel` is indexed, unchanged since, and not a candidate.
    pub(crate) fn can_skip(&self, rel: &Path, md: &std::fs::Metadata, lang: &dyn Language, candidates: &HashSet<u32>) -> bool {
        match self.files.get(rel) {
            Some((id, size, mtime, be)) => {
                !candidates.contains(id) && *size == md.len() && *mtime == mtime_ns(md) && *be == backend(lang)
            }
            None => false,
        }
    }
}
