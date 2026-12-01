mod mcp;

use std::process::ExitCode;

use sqlang_core::{Registry, execute};

/// Add new language backends here, each behind its own cargo feature.
fn registry() -> Registry {
    let registry = Registry::new();
    #[cfg(feature = "lang-js")]
    let registry = registry.register(sqlang_lang_js::JavaScript);
    registry
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "mcp") {
        return match mcp::serve(&registry()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("mcp: {e}");
                ExitCode::FAILURE
            }
        };
    }
    let json = args.iter().any(|a| a == "--json");
    let query = args.iter().filter(|a| *a != "--json").cloned().collect::<Vec<_>>().join(" ");

    if query.is_empty() {
        let langs: Vec<_> = registry().languages().map(|l| l.id()).collect();
        eprintln!(
            "Usage: sqlang \"SELECT call AS fn FROM '*.test.ts' WHERE fn.args[0] === 'x' LIMIT 1\" [--json]\n       sqlang mcp   # MCP server over stdio\nLanguages: {}",
            langs.join(", ")
        );
        return ExitCode::FAILURE;
    }

    let cwd = std::env::current_dir().expect("cwd");
    let out = match execute(&query, &registry(), &cwd) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };

    for w in &out.warnings {
        eprintln!("warning: {w}");
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&out.projected()).expect("serialize"));
    } else {
        for r in &out.rows {
            let rel = r.file.strip_prefix(&cwd).unwrap_or(&r.file);
            println!(
                "// {}:{}:{}-{}:{} [{}] {}",
                rel.display(),
                r.line,
                r.column,
                r.end_line,
                r.end_column,
                r.kind.as_str(),
                r.name
            );
            println!("{}\n", r.text);
        }
        if out.rows.is_empty() {
            eprintln!("0 rows");
        }
    }
    ExitCode::SUCCESS
}
