# Java and Kotlin repository benchmark

`bench_repo.py`, seed 42, five samples per task, `cl100k_base` tokenization. Repositories were cloned into `target/bench/` at these fixed revisions:

| Language | Repository | Commit | Files | Show test | Show function | Call sites | Tests in file | Total typical / SQL-lang | Total oracle / SQL-lang | Warm query median | EXPLAIN ANALYZE median |
|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Java | [spring-projects/spring-petclinic](https://github.com/spring-projects/spring-petclinic) | `1a87d2987d2cb7bd4247859db286b068cad1c40c` | 50 | 11.4× | 9.3× | 1.3× | 16.7× | 11.0× | 1.96× | 7 ms | 8 ms |
| Kotlin | [ktorio/ktor-samples](https://github.com/ktorio/ktor-samples) | `17cc63e648867530a4646386b21ba6ea4e3f9a0c` | 204 | 18.3× | 15.0× | 1.0× | 17.3× | 11.9× | 1.95× | 16 ms | 25 ms |

`typical` uses grep plus a whole-file read; `oracle` uses grep plus the exact block. Per-task ratios are medians. Total ratios use summed token counts across all sampled tasks. SQL-lang token counts include MCP query input and output; the one-time 621-token MCP tool description adds to 2,743 Java tokens or 3,430 Kotlin tokens. The `EXPLAIN ANALYZE` median comes from five warm MCP requests and is measured separately from token counts.

Reproduce using the pinned revisions:

```bash
cargo build --release -p sqlang-cli
python3 bench/bench_repo.py target/bench/spring-petclinic target/release/sqlang --lang java --samples 5 --seed 42
python3 bench/bench_repo.py target/bench/ktor-samples target/release/sqlang --lang kotlin --samples 5 --seed 42
```
