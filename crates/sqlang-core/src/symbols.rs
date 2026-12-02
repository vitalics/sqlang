//! Semantic symbols from an external index (SCIP), used to annotate rows
//! (`extra.symbol`, `extra.definition`) and to rename a symbol everywhere it
//! is used. The core only holds positions; `sqlang-scip` reads the files.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// How `col` / `end_col` count characters within a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Encoding {
    #[default]
    Utf8,
    Utf16,
    Utf32,
}

/// One occurrence of a symbol: 0-based line / column range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Occurrence {
    pub line: u32,
    pub col: u32,
    pub end_line: u32,
    pub end_col: u32,
    pub symbol: String,
    pub definition: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Document {
    pub encoding: Encoding,
    pub occurrences: Vec<Occurrence>,
}

/// Documents keyed by path relative to the project root.
#[derive(Debug, Clone, Default)]
pub struct SymbolIndex {
    pub docs: HashMap<PathBuf, Document>,
}

/// An occurrence resolved to byte offsets in a concrete source text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ByteOccurrence<'a> {
    pub start: usize,
    pub end: usize,
    pub symbol: &'a str,
    pub definition: bool,
}

/// `local N` symbols are only unique within one document.
pub fn is_local(symbol: &str) -> bool {
    symbol.starts_with("local ")
}

impl SymbolIndex {
    pub fn document(&self, rel: &Path) -> Option<&Document> {
        self.docs.get(rel)
    }

    /// Paths of documents that mention `symbol`.
    pub fn documents_with<'a>(&'a self, symbol: &'a str) -> impl Iterator<Item = &'a PathBuf> + 'a {
        self.docs.iter().filter(move |(_, d)| d.occurrences.iter().any(|o| o.symbol == symbol)).map(|(p, _)| p)
    }
}

impl Document {
    /// Resolve every occurrence to byte offsets in `src`. Occurrences that do
    /// not fit the text (stale index) are dropped here; callers that write
    /// must also check the text at each range.
    pub fn resolve<'a>(&'a self, src: &str) -> Vec<ByteOccurrence<'a>> {
        let starts: Vec<usize> = std::iter::once(0).chain(src.match_indices('\n').map(|(i, _)| i + 1)).collect();
        let at = |line: u32, col: u32| -> Option<usize> {
            let ls = *starts.get(line as usize)?;
            let le = starts.get(line as usize + 1).map_or(src.len(), |n| n.saturating_sub(1));
            let text = src.get(ls..le)?;
            let off = match self.encoding {
                Encoding::Utf8 => col as usize,
                Encoding::Utf16 | Encoding::Utf32 => {
                    let mut units = 0u32;
                    let mut bytes = text.len();
                    for (i, ch) in text.char_indices() {
                        if units >= col {
                            bytes = i;
                            break;
                        }
                        units += if self.encoding == Encoding::Utf16 { ch.len_utf16() as u32 } else { 1 };
                    }
                    if units < col {
                        return None;
                    }
                    bytes
                }
            };
            (off <= text.len() && text.is_char_boundary(off)).then_some(ls + off)
        };
        self.occurrences
            .iter()
            .filter_map(|o| {
                let start = at(o.line, o.col)?;
                let end = at(o.end_line, o.end_col)?;
                (start <= end).then_some(ByteOccurrence { start, end, symbol: &o.symbol, definition: o.definition })
            })
            .collect()
    }
}
