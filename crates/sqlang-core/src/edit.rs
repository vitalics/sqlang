//! Text edits → a reviewed, validated, atomically applied change set.
//!
//! Safety rules, in order:
//! 1. Edits in one file must not overlap (DELETE drops edits nested in a
//!    deleted range; other statements fail).
//! 2. Every changed file is re-parsed by its backend. A change that turns a
//!    clean file into one with syntax errors fails the whole plan.
//! 3. Nothing is written until `apply`, and `apply` refuses to overwrite a
//!    file that changed on disk after the plan was made.
//! 4. Only source files inside the working directory are writable: no
//!    absolute paths or `..` escapes (symlinks resolved), nothing under
//!    `.git/`, and only extensions a language backend owns.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::{Error, Registry};

/// Replace `start..end` (byte offsets) with `text`. Empty range = insertion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEdit {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

/// What to do when two edits in one file overlap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Overlap {
    /// Fail: two replacements of the same code are ambiguous.
    Reject,
    /// Keep the outer edit: deleting a block also deletes what is inside it.
    DropContained,
}

#[derive(Debug, Clone)]
pub struct FileChange {
    pub path: PathBuf,
    /// Path relative to the working directory, for display.
    pub rel: String,
    /// `None` when the file is created.
    pub before: Option<String>,
    pub after: String,
    pub edits: usize,
}

/// A dry-run result. Nothing is written until [`Plan::apply`].
#[derive(Debug, Clone, Default)]
pub struct Plan {
    pub changes: Vec<FileChange>,
    pub warnings: Vec<String>,
    /// Rows selected by UPDATE / DELETE / RENAME, even when edits are identical.
    pub matched: usize,
    /// Canonical working directory every change must stay inside.
    pub root: PathBuf,
}

/// Resolve `path` (which may not exist yet) and require it to be inside `root`
/// (canonical) and outside `.git/`. Existing ancestors are canonicalized, so a
/// symlink pointing out of the tree is caught too.
pub(crate) fn confine(root: &Path, path: &Path) -> Result<PathBuf, Error> {
    let outside = || Error::Edit(format!("{}: outside the working directory; refusing to write", path.display()));
    let mut existing = path;
    let mut missing = Vec::new();
    while !existing.exists() {
        missing.push(existing.file_name().ok_or_else(outside)?);
        existing = existing.parent().ok_or_else(outside)?;
    }
    let mut real = existing.canonicalize().map_err(|e| Error::Edit(format!("{}: {e}", path.display())))?;
    for part in missing.into_iter().rev() {
        if part == ".." || part == "." {
            return Err(outside());
        }
        real.push(part);
    }
    if !real.starts_with(root) {
        return Err(outside());
    }
    if real.strip_prefix(root).is_ok_and(|rel| rel.components().any(|c| c.as_os_str() == ".git")) {
        return Err(Error::Edit(format!("{}: refusing to write inside .git/", path.display())));
    }
    Ok(real)
}

impl Plan {
    pub fn edits(&self) -> usize {
        self.changes.iter().map(|c| c.edits).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    /// Unified diff of every change (`--- a/path` / `+++ b/path`).
    pub fn diff(&self) -> String {
        let mut out = String::new();
        for c in &self.changes {
            let before = c.before.as_deref().unwrap_or("");
            let old = if c.before.is_some() { format!("a/{}", c.rel) } else { "/dev/null".to_owned() };
            let diff = similar::TextDiff::from_lines(before, &c.after);
            out.push_str(&diff.unified_diff().context_radius(3).header(&old, &format!("b/{}", c.rel)).to_string());
        }
        out
    }

    /// Write all changes. Each file is checked against the content the plan
    /// was built from, then replaced atomically (temp file + rename).
    pub fn apply(&self) -> Result<(), Error> {
        for c in &self.changes {
            // Re-check: a directory could have been swapped for a symlink since planning.
            confine(&self.root, &c.path)?;
            let now = std::fs::read_to_string(&c.path).ok();
            if now != c.before {
                return Err(Error::Edit(format!("{} changed on disk since the plan was made; re-run", c.rel)));
            }
        }
        for c in &self.changes {
            if let Some(dir) = c.path.parent() {
                std::fs::create_dir_all(dir).map_err(|e| Error::Edit(format!("{}: {e}", c.rel)))?;
            }
            let tmp = c.path.with_extension("sqlang-tmp");
            std::fs::write(&tmp, &c.after)
                .and_then(|_| std::fs::rename(&tmp, &c.path))
                .map_err(|e| Error::Edit(format!("{}: {e}", c.rel)))?;
        }
        Ok(())
    }
}

/// Edits per file, collected before validation.
#[derive(Debug, Default)]
pub(crate) struct Builder {
    files: BTreeMap<PathBuf, (Option<String>, Vec<TextEdit>)>,
}

impl Builder {
    /// `before`: current content, `None` if the file does not exist yet.
    pub fn add(&mut self, path: &Path, before: Option<&str>, edit: TextEdit) {
        let entry = self.files.entry(path.to_path_buf()).or_insert_with(|| (before.map(str::to_owned), Vec::new()));
        entry.1.push(edit);
    }

    pub fn build(self, registry: &Registry, cwd: &Path, overlap: Overlap) -> Result<Plan, Error> {
        let root = cwd.canonicalize().map_err(|e| Error::Edit(format!("{}: {e}", cwd.display())))?;
        let mut plan = Plan { root: root.clone(), ..Plan::default() };
        for (path, (before, mut edits)) in self.files {
            let path = confine(&root, &path)?;
            let rel = path.strip_prefix(&root).unwrap_or(&path).to_string_lossy().into_owned();
            if registry.for_path(&path).is_none() {
                return Err(Error::Edit(format!(
                    "{rel}: no language backend for this file; write statements only change source files"
                )));
            }
            edits.sort_by_key(|e| (e.start, std::cmp::Reverse(e.end)));
            edits.dedup();
            let edits = resolve_overlaps(edits, overlap, &rel)?;
            let src = before.as_deref().unwrap_or("");
            let mut after = src.to_owned();
            for e in edits.iter().rev() {
                if e.end > after.len() || !after.is_char_boundary(e.start) || !after.is_char_boundary(e.end) {
                    return Err(Error::Edit(format!("{rel}: edit {}..{} is outside the file", e.start, e.end)));
                }
                after.replace_range(e.start..e.end, &e.text);
            }
            if before.as_deref() == Some(after.as_str()) {
                continue;
            }
            if let Some(lang) = registry.for_path(&path) {
                if !lang.supports_writes() {
                    return Err(Error::Edit(format!("{rel}: write statements are not supported for {}", lang.id())));
                }
                let was_clean = before.as_deref().is_none_or(|b| lang.check(&path, b).is_ok());
                match lang.check(&path, &after) {
                    Ok(()) => {}
                    Err(e) if was_clean => {
                        return Err(Error::Edit(format!("{rel}: the change would break the file: {e}")));
                    }
                    Err(e) => plan.warnings.push(format!("{rel}: file had syntax errors before the change: {e}")),
                }
            }
            plan.changes.push(FileChange { path, rel, before, after, edits: edits.len() });
        }
        Ok(plan)
    }
}

fn resolve_overlaps(edits: Vec<TextEdit>, mode: Overlap, rel: &str) -> Result<Vec<TextEdit>, Error> {
    let mut out: Vec<TextEdit> = Vec::with_capacity(edits.len());
    for e in edits {
        if let Some(prev) = out.last() {
            // Insertions at the same point are fine; ranges must not intersect.
            let overlaps = e.start < prev.end && prev.start < e.end;
            if overlaps {
                let contained = e.start >= prev.start && e.end <= prev.end;
                match mode {
                    Overlap::DropContained if contained => continue,
                    _ => {
                        return Err(Error::Edit(format!(
                            "{rel}: overlapping edits at bytes {}..{} and {}..{} (nested matches?); narrow the WHERE",
                            prev.start, prev.end, e.start, e.end
                        )));
                    }
                }
            }
        }
        out.push(e);
    }
    Ok(out)
}
