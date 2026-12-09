#![no_main]

use std::path::Path;

use libfuzzer_sys::fuzz_target;
use sqlang_core::Language;
use sqlang_lang_js::JavaScript;

fuzz_target!(|source: String| {
    if let Ok(rows) = JavaScript.extract(Path::new("input.ts"), &source) {
        for row in rows {
            assert!(row.start <= row.end && row.end <= source.len());
            assert!(source.is_char_boundary(row.start) && source.is_char_boundary(row.end));
            assert_eq!(source.get(row.start..row.end), Some(row.text.as_str()));
            if let Some((start, end)) = row.name_span {
                assert!(start <= end && end <= source.len());
                assert!(source.is_char_boundary(start) && source.is_char_boundary(end));
            }
        }
    }
});
