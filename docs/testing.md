# Testing query safety and plans

Run the ordinary suite and lint first:

```bash
cargo test --workspace --offline
cargo clippy --workspace --all-targets --offline -- -D warnings
```

## Reproducible fuzz tests

`crates/sqlang-core/tests/query_fuzz.rs` feeds the statement parser 2,000 generated UTF-8 strings and 768 single-character changes to valid `EXPLAIN` queries. A parse error is an acceptable result; a panic is not. The tests use fixed seeds and print the seed, case number, and input on failure. They need no external fuzzer or corpus.

`crates/sqlang-cli/tests/explain_properties.rs` generates 96 valid SELECT queries over temporary TypeScript files. For each query it compares the `EXPLAIN ANALYZE` returned-row count with normal SELECT execution, and verifies that plain `EXPLAIN` has a plan but no `actual` section. It also checks hash and nested-loop JOIN plans against SELECT cardinality. Run them directly:

```bash
cargo test -p sqlang-core --test query_fuzz --offline
cargo test -p sqlang-cli --test explain_properties --offline
```

These are deterministic fuzz cases in the test suite. For longer exploratory fuzzing, increase the case counts locally, keep the failing seed and input, and add a focused regression case before changing code. They exercise the parser and a generated set of valid plans; they do not replace coverage-guided fuzzing.

## Code mutation testing

Install `cargo-mutants` separately, then run a scoped set of mutants. It copies the source tree to a temporary directory, so the shared checkout is not modified.

```bash
cargo install cargo-mutants
cargo mutants -f crates/sqlang-core/src/explain.rs --test-workspace true -j 2
cargo mutants -f crates/sqlang-core/src/mutate.rs -F local_span --test-workspace true -j 2
cargo mutants -f crates/sqlang-lang-docker/src/lib.rs -j 2
```

`caught` means a test failed for the mutated code. `missed` means the suite still passed: inspect the diff under `mutants.out/diff/`, then add a test for the observable behavior. `unviable` means the mutation did not compile. A mutation score applies only to the selected source and filters; it is not overall code coverage. The import-alias boundary test in `crates/sqlang-cli/tests/conformance.rs` came from a missed `local_span` mutation: replacing the two-sided word-boundary check with a one-sided check selected the `a` in Python `as` instead of the alias.

In the scoped `EXPLAIN` run (2026-12-02), all 5 selected mutants were caught: counter updates, zeroed counters, omitted plan text, and treating plain `EXPLAIN` as `ANALYZE`. The command selected only these mutations:

```bash
cargo mutants -f crates/sqlang-core/src/explain.rs \
  -F 'replace ScanStats::add with|replace n -> usize with 0|delete ! in explain|replace plan ->' \
  --test-workspace true -j 2
```

For line coverage, use a separate target directory when another agent is building in the same checkout:

```bash
CARGO_TARGET_DIR=target/cov-codex cargo llvm-cov --workspace --no-fail-fast --summary-only
CARGO_TARGET_DIR=target/cov-codex cargo llvm-cov report --show-missing-lines --summary-only
```

On the 2026-12-07 checkout, the workspace line coverage was 95.49%; the C backend was 96.69%, C++ 91.07%, `sqlang-core/src/explain.rs` 92.77% and `sqlang-cli/src/main.rs` 93.33%. These numbers are a snapshot, not a test threshold.
