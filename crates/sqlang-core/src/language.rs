use std::path::Path;

use crate::node::CodeNode;

/// Extension point: one implementation per programming language.
///
/// To add a language, create a `sqlang-lang-<id>` crate that implements this
/// trait and register it in `sqlang-cli` (behind a `lang-<id>` feature).
pub trait Language: Send + Sync {
    /// Short stable id, exposed to queries as `alias.lang`.
    fn id(&self) -> &'static str;

    /// File extensions handled by this backend, without the dot.
    fn extensions(&self) -> &'static [&'static str];

    /// Parse `source` and map its AST onto language-agnostic [`CodeNode`]s.
    fn extract(&self, path: &Path, source: &str) -> Result<Vec<CodeNode>, String>;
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
        let ext = path.extension()?.to_str()?;
        self.langs
            .iter()
            .find(|l| l.extensions().contains(&ext))
            .map(|l| l.as_ref())
    }

    pub fn languages(&self) -> impl Iterator<Item = &dyn Language> {
        self.langs.iter().map(|l| l.as_ref())
    }
}
