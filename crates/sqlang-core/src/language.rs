use std::path::Path;

use crate::node::{Category, CodeNode};

/// Extension point: one implementation per programming language.
///
/// To add a language, create a `sqlang-lang-<id>` crate that implements this
/// trait and register it in `sqlang-cli` (behind a `lang-<id>` feature).
pub trait Language: Send + Sync {
    /// Short stable id, exposed to queries as `alias.lang`.
    fn id(&self) -> &'static str;

    /// File extensions handled by this backend, without the dot.
    fn extensions(&self) -> &'static [&'static str];

    /// Path matching for extensionless files such as `Dockerfile`.
    fn matches_path(&self, path: &Path) -> bool {
        path.extension().and_then(|e| e.to_str()).is_some_and(|e| self.extensions().contains(&e))
    }

    /// Extraction version. Part of the cache key: change it whenever the rows
    /// produced for the same source change, so stale cache entries are dropped.
    fn version(&self) -> &'static str;

    /// Every `kind` this backend can emit, with its portable category.
    /// Kind names are usable as SELECT entities (`SELECT struct ...`).
    fn kinds(&self) -> &'static [KindDef];

    /// Parse `source` and map its AST onto language-agnostic [`CodeNode`]s.
    fn extract(&self, path: &Path, source: &str) -> Result<Vec<CodeNode>, String>;

    /// Extraction for query execution. Backends may leave `text` empty when
    /// `start..end` identifies the same slice of `source`; the core fills it
    /// only for rows that survive filtering.
    fn extract_spans(&self, path: &Path, source: &str) -> Result<Vec<CodeNode>, String> {
        self.extract(path, source)
    }

    /// `Err` if `source` has syntax errors. Write statements refuse to turn a
    /// clean file into a broken one. The default only catches what `extract`
    /// rejects; backends with error recovery should report recovered errors too.
    fn check(&self, path: &Path, source: &str) -> Result<(), String> {
        self.extract_spans(path, source).map(|_| ())
    }

    /// Whether replacement text introduces its own documentation comment.
    fn starts_with_doc_comment(&self, _source: &str) -> bool { false }

    /// Start of contiguous documentation comments attached to the statement.
    fn leading_doc_span(&self, _source: &str, _stmt_start: usize) -> Option<usize> { None }

    /// Backends with incomplete syntax validation can disable write statements.
    fn supports_writes(&self) -> bool { true }

    /// `true` if every row's `name` appears verbatim in the file's source
    /// (no normalization, no synthetic names except `<...>` placeholders).
    /// Lets the core skip parsing files that cannot match `WHERE x.name = '...'`.
    fn names_in_source(&self) -> bool { false }
}

#[doc(hidden)]
pub fn starts_doc_comment(source: &str, line: &[&str], block: &[&str]) -> bool {
    let source = source.trim_start();
    line.iter().any(|prefix| source.starts_with(prefix)) || block.iter().any(|prefix| source.starts_with(prefix))
}

#[doc(hidden)]
pub fn attached_doc_span(source: &str, stmt_start: usize, line: &[&str], block: &[(&str, &str)]) -> Option<usize> {
    let mut cursor = source[..stmt_start].rfind('\n').map_or(0, |i| i + 1);
    if !source[cursor..stmt_start].trim().is_empty() {
        return None;
    }
    let original = cursor;
    while cursor > 0 {
        let end = cursor - 1;
        let start = source[..end].rfind('\n').map_or(0, |i| i + 1);
        let text = source[start..end].trim();
        if text.is_empty() {
            break;
        }
        if line.iter().any(|prefix| text.starts_with(prefix)) {
            cursor = start;
            continue;
        }
        let Some((_, close)) = block.iter().find(|(_, close)| text.ends_with(close)) else { break };
        let mut block_start = None;
        let mut scan = start;
        loop {
            let text = source[scan..end].trim();
            if block.iter().any(|(open, _)| text.starts_with(open)) {
                block_start = Some(scan);
                break;
            }
            if scan == 0 {
                break;
            }
            let previous_end = scan - 1;
            scan = source[..previous_end].rfind('\n').map_or(0, |i| i + 1);
        }
        let Some(start) = block_start else { break };
        let _ = close;
        cursor = start;
    }
    (cursor != original).then_some(cursor)
}

/// A language-specific node kind, e.g. `struct` in category `type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KindDef {
    pub name: &'static str,
    pub category: Category,
    /// One line for docs / the MCP tool description.
    pub doc: &'static str,
}

impl KindDef {
    pub const fn new(name: &'static str, category: Category, doc: &'static str) -> Self {
        KindDef { name, category, doc }
    }
}

#[derive(Default)]
pub struct Registry {
    langs: Vec<Box<dyn Language>>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(mut self, lang: impl Language + 'static) -> Self {
        self.langs.push(Box::new(lang));
        self
    }

    pub fn for_path(&self, path: &Path) -> Option<&dyn Language> {
        self.langs
            .iter()
            .find(|l| l.matches_path(path))
            .map(|l| l.as_ref())
    }

    /// Kind names from all backends, deduplicated, in registration order.
    pub fn kind_names(&self) -> Vec<&'static str> {
        let mut out: Vec<&'static str> = Vec::new();
        for k in self.langs.iter().flat_map(|l| l.kinds()) {
            if !out.contains(&k.name) {
                out.push(k.name);
            }
        }
        out
    }

    pub fn languages(&self) -> impl Iterator<Item = &dyn Language> {
        self.langs.iter().map(|l| l.as_ref())
    }
}
