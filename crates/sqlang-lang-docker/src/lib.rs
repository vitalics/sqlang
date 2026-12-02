//! Dockerfile and Containerfile backend. Each logical instruction is one row.

use std::collections::BTreeMap;
use std::path::Path;

use sqlang_core::{Category, CodeNode, KindDef, Language, LineIndex, Value};

pub struct Docker;

const KINDS: &[KindDef] = &[
    KindDef::new("stage", Category::Module, "FROM build stage"),
    KindDef::new("instruction", Category::Call, "Dockerfile instruction"),
    KindDef::new("variable", Category::Variable, "ARG or ENV binding"),
];

impl Language for Docker {
    fn id(&self) -> &'static str {
        "docker"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["dockerfile"]
    }
    fn matches_path(&self, path: &Path) -> bool {
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            return false;
        };
        matches!(name, "Dockerfile" | "Containerfile")
            || name.starts_with("Dockerfile.")
            || name.starts_with("Containerfile.")
            || name.ends_with(".dockerfile")
    }
    fn version(&self) -> &'static str {
        concat!(env!("CARGO_PKG_VERSION"), "+1")
    }
    fn kinds(&self) -> &'static [KindDef] {
        KINDS
    }
    fn extract(&self, path: &Path, source: &str) -> Result<Vec<CodeNode>, String> {
        collect(path, source, true)
    }
    fn extract_spans(&self, path: &Path, source: &str) -> Result<Vec<CodeNode>, String> {
        collect(path, source, false)
    }
    fn supports_writes(&self) -> bool {
        false
    }
}

fn collect(path: &Path, source: &str, include_text: bool) -> Result<Vec<CodeNode>, String> {
    let lines = LineIndex::new(source);
    let mut out = Vec::new();
    let mut offset = 0;
    let mut pending: Option<(usize, usize)> = None;
    for physical in source.split_inclusive('\n') {
        let line = physical.trim_end_matches(['\n', '\r']);
        let start = offset + line.len() - line.trim_start().len();
        let trimmed = line.trim_start();
        offset += physical.len();
        if pending.is_none() && (trimmed.is_empty() || trimmed.starts_with('#')) {
            continue;
        }
        let first = pending.map_or(start, |(s, _)| s);
        let end = offset - physical.len() + line.len();
        let continuation = line.trim_end().ends_with('\\');
        if continuation {
            pending = Some((first, end));
            continue;
        }
        pending = None;
        let raw = &source[first..end];
        let keyword_end = raw.find(char::is_whitespace).unwrap_or(raw.len());
        let keyword = raw[..keyword_end].to_ascii_uppercase();
        let payload = raw[keyword_end..].trim();
        let (kind, category, name) = match keyword.as_str() {
            "FROM" => {
                let words: Vec<_> = payload.split_whitespace().collect();
                let name = words
                    .windows(2)
                    .find(|w| w[0].eq_ignore_ascii_case("AS"))
                    .map_or_else(
                        || {
                            words
                                .iter()
                                .find(|w| !w.starts_with("--"))
                                .unwrap_or(&"")
                                .to_string()
                        },
                        |w| w[1].to_owned(),
                    );
                ("stage", Category::Module, name)
            }
            "ARG" | "ENV" => {
                let name = payload
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .split('=')
                    .next()
                    .unwrap_or("")
                    .to_owned();
                ("variable", Category::Variable, name)
            }
            _ => ("instruction", Category::Call, keyword.clone()),
        };
        let (line, column) = lines.position(first);
        let (end_line, end_column) = lines.position(end);
        let mut extra = BTreeMap::new();
        extra.insert("directive".into(), Value::from(keyword));
        out.push(CodeNode {
            kind,
            category,
            lang: "docker",
            name,
            args: if payload.is_empty() {
                Vec::new()
            } else {
                vec![Value::from(payload)]
            },
            generics: Vec::new(),
            text: if include_text {
                raw.to_owned()
            } else {
                String::new()
            },
            file: path.to_path_buf(),
            start: first,
            end,
            name_span: None,
            stmt_span: None,
            line,
            column,
            end_line,
            end_column,
            meta: BTreeMap::new(),
            extra,
        });
    }
    if pending.is_some() {
        return Err("unfinished Dockerfile line continuation".into());
    }
    Ok(out)
}
