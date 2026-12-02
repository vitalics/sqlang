//! File discovery: walk only the directories a query's globs can match, in
//! parallel, and remember the listing for the rest of the query (JOIN sides
//! over the same tree walk it once).

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

use ignore::{WalkBuilder, WalkState};

/// Directory listings already walked during one query, keyed by base dir.
#[derive(Debug, Default)]
pub struct WalkMemo(Mutex<HashMap<PathBuf, Arc<Vec<PathBuf>>>>);

fn is_glob(part: &str) -> bool {
    part.contains(['*', '?', '[', '{'])
}

/// The literal directory prefix of a pattern, relative to cwd:
/// `'packages/vite/src/**/*.ts'` → `packages/vite/src`, `'src/a.ts'` → `src`,
/// `'*.ts'` (matched by file name anywhere) → `` (the whole tree).
pub(crate) fn glob_base(pat: &str) -> PathBuf {
    if !pat.contains('/') {
        return PathBuf::new();
    }
    let parts: Vec<&str> = pat.trim_start_matches("./").split('/').collect();
    let mut base = PathBuf::new();
    // The last part is a file name (or pattern): never a base directory.
    for part in &parts[..parts.len() - 1] {
        if is_glob(part) || *part == ".." || part.is_empty() {
            break;
        }
        base.push(part);
    }
    base
}

/// Distinct bases, dropping any that lie inside another.
pub(crate) fn bases(from: &[String]) -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = from.iter().map(|p| glob_base(p)).collect();
    all.sort();
    all.dedup();
    let mut out: Vec<PathBuf> = Vec::new();
    for b in all {
        if !out.iter().any(|o| b.starts_with(o)) {
            out.push(b);
        }
    }
    out
}

/// Every file under `cwd/base` (respecting .gitignore / hidden), in parallel.
fn walk_dir(cwd: &Path, base: &Path) -> Vec<PathBuf> {
    let root = cwd.join(base);
    // A base that escapes cwd cannot match a cwd-relative glob anyway.
    if !root.is_dir() || base.components().any(|c| matches!(c, Component::ParentDir)) {
        return Vec::new();
    }
    let found = Mutex::new(Vec::new());
    WalkBuilder::new(&root).build_parallel().run(|| {
        let found = &found;
        Box::new(move |entry| {
            if let Ok(e) = entry
                && e.file_type().is_some_and(|t| t.is_file())
            {
                found.lock().unwrap().push(e.into_path());
            }
            WalkState::Continue
        })
    });
    found.into_inner().unwrap()
}

/// Files under the query's bases; walked at most once per base when a memo
/// is shared. Returns the files and how many entries were actually walked.
pub(crate) fn files(cwd: &Path, from: &[String], memo: Option<&WalkMemo>) -> (Vec<PathBuf>, usize) {
    let mut out = Vec::new();
    let mut walked = 0;
    for base in bases(from) {
        let listing = match memo {
            Some(m) => {
                if let Some(hit) = m.0.lock().unwrap().get(&base) {
                    out.extend(hit.iter().cloned());
                    continue;
                }
                let l = Arc::new(walk_dir(cwd, &base));
                m.0.lock().unwrap().insert(base.clone(), l.clone());
                l
            }
            None => Arc::new(walk_dir(cwd, &base)),
        };
        walked += listing.len();
        out.extend(listing.iter().cloned());
    }
    (out, walked)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bases_from_globs() {
        assert_eq!(glob_base("*.ts"), PathBuf::new());
        assert_eq!(glob_base("packages/vite/src/**/*.ts"), PathBuf::from("packages/vite/src"));
        assert_eq!(glob_base("src/a.ts"), PathBuf::from("src"));
        assert_eq!(glob_base("./src/*/x.ts"), PathBuf::from("src"));
        assert_eq!(glob_base("**/join/lib.mts"), PathBuf::new());
        assert_eq!(glob_base("src/{a,b}/*.ts"), PathBuf::from("src"));
        assert_eq!(glob_base("../x/*.ts"), PathBuf::new());
        let b = bases(&["src/a/*.ts".into(), "src/**/*.rs".into(), "lib/*.ts".into(), "src/a/b/*.ts".into()]);
        assert_eq!(b, [PathBuf::from("lib"), PathBuf::from("src")]);
        assert_eq!(bases(&["*.ts".into(), "src/*.ts".into()]), [PathBuf::new()]);
    }
}
