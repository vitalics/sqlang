use std::path::Path;

use sqlang_core::{Category, Language, Value};
use sqlang_lang_docker::Docker;

#[test]
fn extracts_stages_variables_and_multiline_instructions() {
    let source = "# syntax=docker/dockerfile:1\nFROM python:3.12 AS build\nARG VERSION=1\nENV APP_HOME=/app\nRUN echo hello \\\n    && echo world\nCOPY . /app\nFROM build AS final\nCMD [\"python\", \"app.py\"]\n";
    let rows = Docker.extract(Path::new("Dockerfile"), source).unwrap();
    assert_eq!(
        rows.iter().map(|r| r.kind).collect::<Vec<_>>(),
        [
            "stage",
            "variable",
            "variable",
            "instruction",
            "instruction",
            "stage",
            "instruction"
        ]
    );
    assert_eq!(rows[0].name, "build");
    assert_eq!(rows[1].name, "VERSION");
    assert_eq!(rows[2].name, "APP_HOME");
    assert_eq!(rows[3].name, "RUN");
    assert_eq!(rows[3].category, Category::Call);
    assert_eq!(rows[3].args.len(), 1);
    assert!(matches!(&rows[3].args[0], Value::Str(s) if s.contains("echo world")));
    assert_eq!(rows[3].end_line, 6);
    assert_eq!(rows[5].name, "final");
    assert!(rows.iter().all(|r| r.text == source[r.start..r.end]));
}

#[test]
fn matches_dockerfile_names_and_rejects_dangling_continuation() {
    for path in [
        "Dockerfile",
        "Dockerfile.dev",
        "Containerfile",
        "build.dockerfile",
    ] {
        assert!(Docker.matches_path(Path::new(path)), "{path}");
    }
    assert!(!Docker.matches_path(Path::new("docker.txt")));
    assert!(
        Docker
            .extract(Path::new("Dockerfile"), "RUN echo \\")
            .is_err()
    );
}

#[test]
fn metadata_path_variants_and_spans_only() {
    assert_eq!(Docker.id(), "docker");
    assert_eq!(Docker.extensions(), ["dockerfile"]);
    assert_eq!(Docker.version(), concat!(env!("CARGO_PKG_VERSION"), "+1"));
    assert_eq!(
        Docker.kinds().iter().map(|k| k.name).collect::<Vec<_>>(),
        ["stage", "instruction", "variable"]
    );
    assert!(!Docker.supports_writes());
    for path in [
        "Containerfile.ci",
        "build.dockerfile",
        "nested/Dockerfile.prod",
    ] {
        assert!(Docker.matches_path(Path::new(path)), "{path}");
    }
    for path in [
        "build.Dockerfile",
        "dockerfile",
        "Containerfilex",
        "build.txt",
    ] {
        assert!(!Docker.matches_path(Path::new(path)), "{path}");
    }
    let source = "\n# comment\n  from --platform=linux/amd64 alpine:3.20\nENV EMPTY\nRUN\n";
    let rows = Docker.extract(Path::new("Dockerfile"), source).unwrap();
    let spans = Docker
        .extract_spans(Path::new("Dockerfile"), source)
        .unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(spans.len(), rows.len());
    assert_eq!(rows[0].name, "alpine:3.20");
    assert_eq!((rows[0].line, rows[0].column), (3, 3));
    assert_eq!(rows[1].name, "EMPTY");
    assert_eq!(rows[2].name, "RUN");
    assert!(rows[2].args.is_empty());
    for (row, span) in rows.iter().zip(&spans) {
        assert_eq!(row.text, source[row.start..row.end]);
        assert_eq!(
            (row.start, row.end, row.name.as_str()),
            (span.start, span.end, span.name.as_str())
        );
        assert_eq!(span.text, "");
    }
}

#[test]
fn from_without_alias_empty_bindings_and_no_final_newline() {
    let source = "FROM --platform=linux/amd64 busybox\nFROM\nARG\nENV KEY=value\nHEALTHCHECK NONE";
    let rows = Docker.extract(Path::new("Containerfile"), source).unwrap();
    assert_eq!(
        rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
        ["busybox", "", "", "KEY", "HEALTHCHECK"]
    );
    assert_eq!(rows[1].args, Vec::<Value>::new());
    assert_eq!(rows[2].args, Vec::<Value>::new());
    assert_eq!(rows[3].args, [Value::from("KEY=value")]);
    assert_eq!(rows[4].args, [Value::from("NONE")]);
    assert_eq!(rows[4].text, "HEALTHCHECK NONE");
}

#[cfg(unix)]
#[test]
fn non_utf8_file_name_does_not_match() {
    use std::os::unix::ffi::OsStrExt;

    let path = Path::new(std::ffi::OsStr::from_bytes(b"Dockerfile\xff"));
    assert!(!Docker.matches_path(path));
}
