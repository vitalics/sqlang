use sqlang_core::LineIndex;

#[test]
fn every_utf8_boundary_has_the_expected_character_column() {
    let source = "aé🙂z\nЖ漢字\nplain\n";
    let index = LineIndex::new(source);
    let mut expected = (1, 1);
    for (offset, ch) in source.char_indices() {
        assert_eq!(index.position(offset), expected, "offset {offset}");
        if ch == '\n' {
            expected = (expected.0 + 1, 1);
        } else {
            expected.1 += 1;
        }
    }
    assert_eq!(index.position(source.len()), expected);
}
