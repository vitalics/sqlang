//! Reproducible parser fuzzing without an external corpus or network dependency.

use sqlang_core::parse_statement;

fn next(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

#[test]
fn random_utf8_sql_never_panics() {
    const CHARS: &[char] = &[
        'S', 'E', 'L', 'C', 'T', 'X', 'P', 'A', 'I', 'N', 'Z', 'J', 'O', 'W', 'H', 'R', ' ', '\n',
        '\t', '\'', '"', '(', ')', '[', ']', ',', '.', '*', '=', '!', '<', '>', '/', '\\', ';',
        '-', '_', '0', '1', '9', 'é', 'λ', '中', '💡',
    ];
    let mut seed = 0xF022_2026_0012u64;
    for case in 0..2_000 {
        let length = (next(&mut seed) % 161) as usize;
        let input: String = (0..length)
            .map(|_| CHARS[(next(&mut seed) as usize) % CHARS.len()])
            .collect();
        let result = std::panic::catch_unwind(|| parse_statement(&input));
        assert!(
            result.is_ok(),
            "seed 0xF02220260012, case {case}, input {input:?}"
        );
    }
}

#[test]
fn single_character_mutations_of_explain_queries_never_panic() {
    let corpus = [
        "EXPLAIN SELECT call AS c FROM '*.ts' WHERE c.name = 'x' LIMIT 1",
        "EXPLAIN ANALYZE SELECT call AS c FROM '*.ts' LEFT JOIN function AS f ON c.name = f.name WHERE f IS NULL",
        "EXPLAIN ANALYZE SELECT call AS c (name, count(*) AS n) FROM '*.ts' GROUP BY c.name HAVING n > 1 ORDER BY n DESC LIMIT 3",
    ];
    let alphabet = [' ', '\'', '(', ')', '=', '!', '*', 'é'];
    let mut seed = 0xC0DE_2026_0012u64;
    for (sample, original) in corpus.iter().enumerate() {
        for case in 0..256 {
            let mut chars: Vec<char> = original.chars().collect();
            let pos = (next(&mut seed) as usize) % (chars.len() + 1);
            match next(&mut seed) % 3 {
                0 if pos < chars.len() => {
                    chars.remove(pos);
                }
                1 if pos < chars.len() => {
                    chars[pos] = alphabet[(next(&mut seed) as usize) % alphabet.len()];
                }
                _ => chars.insert(pos, alphabet[(next(&mut seed) as usize) % alphabet.len()]),
            }
            let input: String = chars.into_iter().collect();
            let result = std::panic::catch_unwind(|| parse_statement(&input));
            assert!(
                result.is_ok(),
                "seed 0xC0DE20260012, corpus {sample}, case {case}, input {input:?}"
            );
        }
    }
}
