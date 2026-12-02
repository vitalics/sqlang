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

    /// Backends with incomplete syntax validation can disable write statements.
    fn supports_writes(&self) -> bool { true }

    /// `true` if every row's `name` appears verbatim in the file's source
    /// (no normalization, no synthetic names except `<...>` placeholders).
    /// Lets the core skip parsing files that cannot match `WHERE x.name = '...'`.
    fn names_in_source(&self) -> bool { false }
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
