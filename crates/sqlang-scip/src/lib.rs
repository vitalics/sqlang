//! Read a SCIP index (`index.scip`, as written by rust-analyzer, scip-typescript,
//! scip-python, scip-go, scip-dotnet, ...) into the core's [`SymbolIndex`].

use std::path::{Path, PathBuf};

use protobuf::Message;
use scip::types::{Index, PositionEncoding, SymbolRole};
use sqlang_core::{Occurrence, SymbolDocument, SymbolEncoding, SymbolIndex};

/// Load an index file. Errors are messages ready to show to the user.
pub fn load(path: &Path) -> Result<SymbolIndex, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    from_bytes(&bytes).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn from_bytes(bytes: &[u8]) -> Result<SymbolIndex, String> {
    let index = Index::parse_from_bytes(bytes).map_err(|e| format!("not a SCIP index: {e}"))?;
    Ok(convert(&index))
}

pub fn convert(index: &Index) -> SymbolIndex {
    let mut out = SymbolIndex::default();
    for doc in &index.documents {
        let encoding = match doc.position_encoding.enum_value_or_default() {
            PositionEncoding::UTF16CodeUnitOffsetFromLineStart => SymbolEncoding::Utf16,
            PositionEncoding::UTF32CodeUnitOffsetFromLineStart => SymbolEncoding::Utf32,
            // Unspecified: indexers in practice emit UTF-8 offsets.
            _ => SymbolEncoding::Utf8,
        };
        let occurrences = doc
            .occurrences
            .iter()
            .filter(|o| !o.symbol.is_empty())
            .filter_map(|o| {
                // [line, col, end_col] (single line) or [line, col, end_line, end_col].
                let r: Vec<u32> = o.range.iter().map(|&v| u32::try_from(v).ok()).collect::<Option<_>>()?;
                let (line, col, end_line, end_col) = match r.as_slice() {
                    [l, c, ec] => (*l, *c, *l, *ec),
                    [l, c, el, ec] => (*l, *c, *el, *ec),
                    _ => return None,
                };
                Some(Occurrence {
                    line,
                    col,
                    end_line,
                    end_col,
                    symbol: o.symbol.clone(),
                    definition: o.symbol_roles & SymbolRole::Definition as i32 != 0,
                })
            })
            .collect();
        out.docs.insert(PathBuf::from(&doc.relative_path), SymbolDocument { encoding, occurrences });
    }
    out
}
