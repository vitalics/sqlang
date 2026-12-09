mod compact;
mod mcp;
mod self_update;

use std::path::PathBuf;
use std::process::ExitCode;

use sqlang_core::{Cache, CacheStrategy, DEFAULT_CACHE_LOCATION, Options, Registry, Statement, execute_with};

/// Add new language backends here, each behind its own cargo feature.
fn registry() -> Registry {
    let registry = Registry::new();
    #[cfg(feature = "lang-js")]
    let registry = registry.register(sqlang_lang_js::JavaScript);
    #[cfg(feature = "lang-py")]
    let registry = registry.register(sqlang_lang_py::Python);
    #[cfg(feature = "lang-rust")]
    let registry = registry.register(sqlang_lang_rust::Rust);
    #[cfg(feature = "lang-go")]
    let registry = registry.register(sqlang_lang_go::Go);
    #[cfg(feature = "lang-csharp")]
    let registry = registry.register(sqlang_lang_csharp::CSharp);
    #[cfg(feature = "lang-java")]
    let registry = registry.register(sqlang_lang_java::Java);
    #[cfg(feature = "lang-kotlin")]
    let registry = registry.register(sqlang_lang_kotlin::Kotlin);
    #[cfg(feature = "lang-cpp")]
    let registry = registry.register(sqlang_lang_cpp::Cpp);
    #[cfg(feature = "lang-c")]
    let registry = registry.register(sqlang_lang_c::C);
    #[cfg(feature = "lang-docker")]
    let registry = registry.register(sqlang_lang_docker::Docker);
    registry
}

const USAGE: &str = "\
Usage: sqlang [flags] \"SELECT call AS c FROM '*.test.ts' WHERE c.args[0] = 'x' LIMIT 1\"
       sqlang help             # show this help and exit
       sqlang mcp [cache flags]   # MCP server over stdio
       sqlang index [--index-location <path>]   # build the name index
       sqlang agents-md           # print a CLAUDE.md / AGENTS.md section: use sqlang via the shell
       sqlang self-update [--check] [--version <vX.Y.Z>]   # update from GitHub Releases

Flags:
  -h, --help                  show this help and exit
  --json                      JSON rows (field list applies)
  --compact                   token-lean text: table, or blocks when text is selected
  --stats                     print cache hits / misses to stderr
  --scip <index.scip>         semantic index: extra.symbol on rows, RENAME ... TO
  --index                     use the name index (.sqlangindex): name queries skip unchanged files unread
  --index-location <path>     index file (implies --index); build it with `sqlang index`
  --write                     apply UPDATE / DELETE / INSERT / UPSERT (default: dry run, prints a diff)
Cache (like eslint --cache):
  --cache                     reuse rows of unchanged files
  --cache-location <path>     cache file (default: .sqlangcache in cwd)
  --cache-strategy <s>        metadata (mtime + size, default) | content (hash)";

/// Flags shared by the CLI and `sqlang mcp`.
#[derive(Debug, Default)]
pub struct Flags {
    pub help: bool,
    pub json: bool,
    pub compact: bool,
    pub stats: bool,
    pub scip: Option<PathBuf>,
    pub index: bool,
    pub index_location: Option<PathBuf>,
    pub write: bool,
    pub cache: bool,
    pub cache_location: Option<PathBuf>,
    pub cache_strategy: CacheStrategy,
    pub rest: Vec<String>,
}

impl Flags {
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Flags, String> {
        let mut f = Flags::default();
        let mut it = args.into_iter();
        while let Some(a) = it.next() {
            match a.as_str() {
                "-h" | "--help" => f.help = true,
                "--json" => f.json = true,
                "--compact" => f.compact = true,
                "--stats" => f.stats = true,
                "--index" => f.index = true,
                "--index-location" => {
                    f.index = true;
                    f.index_location = Some(it.next().ok_or("--index-location needs a path")?.into());
                }
                "--scip" => f.scip = Some(it.next().ok_or("--scip needs a path to index.scip")?.into()),
                "--write" => f.write = true,
                "--cache" => f.cache = true,
                "--cache-location" => {
                    f.cache = true;
                    f.cache_location = Some(it.next().ok_or("--cache-location needs a path")?.into());
                }
                "--cache-strategy" => {
                    f.cache = true;
                    let s = it.next().ok_or("--cache-strategy needs a value")?;
                    f.cache_strategy = CacheStrategy::parse(&s)
                        .ok_or_else(|| format!("unknown cache strategy '{s}': use metadata or content"))?;
                }
                s if s.starts_with("--") => return Err(format!("unknown flag {s}")),
                _ => f.rest.push(a),
            }
        }
        Ok(f)
    }

    /// Load the cache if `--cache` was given. Relative locations resolve against `cwd`.
    pub fn load_cache(&self, cwd: &std::path::Path) -> Option<Cache> {
        self.cache.then(|| {
            let loc = self.cache_location.clone().unwrap_or_else(|| DEFAULT_CACHE_LOCATION.into());
            Cache::load(cwd.join(loc), self.cache_strategy)
        })
    }
}

fn help_text() -> String {
    let langs: Vec<_> = registry().languages().map(|l| l.id()).collect();
    format!("{USAGE}\n\nLanguages: {}", langs.join(", "))
}

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "help") {
        println!("{}", help_text());
        return ExitCode::SUCCESS;
    }
    if args.first().is_some_and(|a| a == "agents-md") {
        print!("{}", agents_md(&registry()));
        return ExitCode::SUCCESS;
    }
    if args.first().is_some_and(|a| a == "self-update") {
        args.remove(0);
        return match self_update::run(args) {
            Ok(message) => {
                println!("{message}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("self-update: {e}");
                ExitCode::FAILURE
            }
        };
    }
    let is_mcp = args.first().is_some_and(|a| a == "mcp");
    let is_index = args.first().is_some_and(|a| a == "index");
    if is_mcp || is_index {
        args.remove(0);
    }
    let flags = match Flags::parse(args) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("{e}\n\n{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    if flags.help {
        println!("{}", help_text());
        return ExitCode::SUCCESS;
    }
    let cwd = std::env::current_dir().expect("cwd");
    let cache = flags.load_cache(&cwd);
    let index_path = cwd.join(flags.index_location.clone().unwrap_or_else(|| sqlang_core::DEFAULT_INDEX_LOCATION.into()));
    if is_index {
        let (ix, st) = sqlang_core::NameIndex::build(&cwd, &registry());
        if let Err(e) = ix.save(&index_path) {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
        eprintln!(
            "indexed {} files ({} names{}) in {:.0} ms → {}",
            st.files,
            st.keys,
            if st.failed > 0 { format!(", {} unparsable files left out", st.failed) } else { String::new() },
            st.ms,
            index_path.display()
        );
        return ExitCode::SUCCESS;
    }
    let names = match flags.index.then(|| sqlang_core::NameIndex::load(&index_path)).filter(|_| !is_mcp) {
        Some(Ok(ix)) => Some(ix),
        Some(Err(e)) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
        None => None,
    };
    let symbols = match flags.scip.as_ref().filter(|_| !is_mcp).map(|p| sqlang_scip::load(&cwd.join(p))) {
        Some(Ok(ix)) => Some(ix),
        Some(Err(e)) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
        None => None,
    };

    if is_mcp {
        return match mcp::serve(&registry(), cache.as_ref(), flags.scip.as_ref().map(|p| cwd.join(p)), flags.index.then_some(index_path)) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("mcp: {e}");
                ExitCode::FAILURE
            }
        };
    }

    let query = flags.rest.join(" ");
    if query.is_empty() {
        eprintln!("{}", help_text());
        return ExitCode::FAILURE;
    }

    let statement = match sqlang_core::parse_statement(&query) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    if let Statement::Explain { query, analyze } = &statement {
        let mut opts = Options::new(&cwd);
        if let Some(ix) = &names {
            opts = opts.index(ix);
        }
        if let Some(ix) = &symbols {
            opts = opts.symbols(ix);
        }
        if let Some(c) = &cache {
            opts = opts.cache(c);
        }
        let res = sqlang_core::explain(query, *analyze, &registry(), &opts);
        save_index(names.as_ref(), &index_path, &cwd, flags.stats);
        return match res {
            Ok(text) => {
                print!("{text}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        };
    }
    if !matches!(statement, Statement::Select(_)) {
        let code = mutate(&statement, &cwd, &flags, symbols.as_ref(), names.as_ref());
        save_index(names.as_ref(), &index_path, &cwd, flags.stats);
        return code;
    }

    let mut opts = Options::new(&cwd);
    if let Some(ix) = &names {
        opts = opts.index(ix);
    }
    if let Some(ix) = &symbols {
        opts = opts.symbols(ix);
    }
    if let Some(c) = &cache {
        opts = opts.cache(c);
    }
    let result = execute_with(&query, &registry(), &opts);
    save_index(names.as_ref(), &index_path, &cwd, flags.stats);
    if let Some(c) = &cache {
        if let Err(e) = c.save() {
            eprintln!("warning: cache not saved to {}: {e}", c.location().display());
        }
        if flags.stats {
            let s = c.stats();
            eprintln!("cache: {} hits, {} misses, {} files in {}", s.hits, s.misses, c.len(), c.location().display());
        }
    }
    let out = match result {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };

    for w in &out.warnings {
        eprintln!("warning: {w}");
    }
    // Groups are objects, not code rows: the compact table is their text form.
    if flags.compact || (out.grouped.is_some() && !flags.json) {
        println!("{}", compact::render_with(&out.projected(), &out.warnings, out.files_searched, out.coverage.as_deref()));
        return ExitCode::SUCCESS;
    }
    if flags.json {
        println!("{}", serde_json::to_string_pretty(&out.projected()).expect("serialize"));
    } else {
        let header = |r: &sqlang_core::CodeNode| {
            let rel = r.file.strip_prefix(&cwd).unwrap_or(&r.file);
            format!(
                "{}:{}:{}-{}:{} [{}] {}",
                rel.display(),
                r.line,
                r.column,
                r.end_line,
                r.end_column,
                r.kind,
                r.name
            )
        };
        match &out.joined {
            None => {
                for r in &out.rows {
                    println!("// {}\n{}\n", header(r), r.text);
                }
            }
            Some(j) => {
                for (i, t) in j.tuples.iter().enumerate() {
                    println!("// ── row {}", i + 1);
                    for (alias, node) in j.aliases.iter().zip(t) {
                        match node {
                            Some(r) => println!("// {alias}: {}\n{}", header(r), r.text),
                            None => println!("// {alias}: NULL"),
                        }
                    }
                    println!();
                }
            }
        }
        if out.is_empty() {
            eprintln!("0 rows");
        }
    }
    ExitCode::SUCCESS
}

/// Write statements: print the diff; apply only with `--write`.
fn mutate(
    statement: &Statement,
    cwd: &std::path::Path,
    flags: &Flags,
    symbols: Option<&sqlang_core::SymbolIndex>,
    names: Option<&sqlang_core::NameIndex>,
) -> ExitCode {
    let mut opts = Options::new(cwd);
    if let Some(ix) = symbols {
        opts = opts.symbols(ix);
    }
    if let Some(ix) = names {
        opts = opts.index(ix);
    }
    let plan = match sqlang_core::plan(statement, &registry(), &opts) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    for w in &plan.warnings {
        eprintln!("warning: {w}");
    }
    let applied = flags.write && !plan.is_empty();
    if applied && let Err(e) = plan.apply() {
        eprintln!("{e}");
        return ExitCode::FAILURE;
    }
    if flags.json {
        let files: Vec<_> = plan
            .changes
            .iter()
            .map(|c| serde_json::json!({ "path": c.rel, "edits": c.edits, "created": c.before.is_none() }))
            .collect();
        let body = serde_json::json!({
            "applied": applied,
            "files": files,
            "edits": plan.edits(),
            "matched": plan.matched,
            "diff": plan.diff(),
            "warnings": plan.warnings,
        });
        println!("{}", serde_json::to_string_pretty(&body).expect("serialize"));
    } else {
        print!("{}", plan.diff());
    }
    let n = plan.changes.len();
    if plan.is_empty() {
        eprintln!("matched {} rows, result identical", plan.matched);
    } else if applied {
        eprintln!("applied {} edit(s) in {n} file(s)", plan.edits());
    } else {
        eprintln!("dry run: {} edit(s) in {n} file(s); re-run with --write to apply", plan.edits());
    }
    ExitCode::SUCCESS
}

/// A section for CLAUDE.md / AGENTS.md: using sqlang through the shell costs
/// no MCP schema and no tool-loading turn (measured in docs/benchmark.md).
fn agents_md(registry: &Registry) -> String {
    format!(
        "## Code search and refactoring: sqlang\n\n\
Use `sqlang` (SQL over the code base) instead of grep to find definitions, call sites, tests and imports, \
and to show a block of code. Results are exact rows with `path:line`, and the header says what was covered, \
so they do not need re-checking with grep.\n\n\
Run from the repo root: `sqlang --compact \"<SQL>\"`\n\n\
```\n{}\n```\n\n\
Refactoring: same command; prints a diff, add `--write` to apply.\n\n\
```\n{}\n```\n\n\
Allow it without prompts in `.claude/settings.json`:\n\n\
```json\n{{ \"permissions\": {{ \"allow\": [\"Bash(sqlang:*)\"] }} }}\n```\n",
        mcp::query_description(registry),
        mcp::mutate_description()
    )
}

/// Write back index entries of files a query had to re-parse (new / changed),
/// so the name index stays fresh without re-running `sqlang index`.
fn save_index(names: Option<&sqlang_core::NameIndex>, path: &std::path::Path, cwd: &std::path::Path, stats: bool) {
    let Some(ix) = names else { return };
    match ix.save_updates(path, cwd) {
        Ok(0) => {}
        Ok(n) if stats => eprintln!("index: {n} file(s) refreshed in {}", path.display()),
        Ok(_) => {}
        Err(e) => eprintln!("warning: index not updated: {e}"),
    }
}
