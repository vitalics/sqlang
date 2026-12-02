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
