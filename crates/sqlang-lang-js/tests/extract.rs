use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use sqlang_core::{
    Cache, CacheStrategy, Category, CodeNode, Language, Options, Registry, Value, execute,
    execute_with,
};
use sqlang_lang_js::{CLASS_PLACEHOLDER, FN_PLACEHOLDER, JavaScript};

fn extract(path: &str, source: &str) -> Vec<CodeNode> {
    JavaScript.extract(Path::new(path), source).unwrap()
}

fn row<'a>(rows: &'a [CodeNode], kind: &str, name: &str) -> &'a CodeNode {
    rows.iter()
        .find(|r| r.kind == kind && r.name == name)
        .unwrap_or_else(|| panic!("missing {kind} {name}"))
}

#[test]
fn calls_have_literal_arguments_and_keep_full_source() {
    let rows = extract(
        "sample.ts",
        "run('a\\n', 12, true, null, `hello`, (x) => x, function () {}, class {}, { key: 1 });",
    );
    let call = row(&rows, "call", "run");
    assert_eq!(call.category, Category::Call);
    assert_eq!(
        call.args,
        vec![
            Value::from("a\n"),
            Value::Num(12.0),
            Value::Bool(true),
            Value::Null,
            Value::from("hello"),
            Value::from(FN_PLACEHOLDER),
            Value::from(FN_PLACEHOLDER),
            Value::from(CLASS_PLACEHOLDER),
            Value::from("{ key: 1 }"),
        ]
    );
    assert!(call.text.contains("function () {}"));
    assert_eq!(call.file, Path::new("sample.ts"));
    assert!(call.meta.is_empty(), "file metadata belongs to the core");
}

#[test]
fn definitions_include_names_parameters_and_modifiers() {
    let rows = extract(
        "sample.ts",
        "async function* load<T>(key: T) { return key; }\nconst map = async <T>(item: T) => item;\nclass Store extends Base<string> { async get(id: number) { return id; } }",
    );
    let function = row(&rows, "function", "load");
    assert_eq!(function.args, [Value::from("key: T")]);
    assert_eq!(function.generics, ["T"]);
    assert_eq!(function.extra["async"], Value::Bool(true));
    assert_eq!(function.extra["generator"], Value::Bool(true));

    let arrow = row(&rows, "arrow", "map");
    assert_eq!(arrow.args, [Value::from("item: T")]);
    assert_eq!(arrow.generics, ["T"]);
    assert_eq!(arrow.extra["async"], Value::Bool(true));

    let class = row(&rows, "class", "Store");
    assert_eq!(class.extra["extends"], Value::from("Base<string>"));
    let method = row(&rows, "method", "get");
    assert_eq!(method.args, [Value::from("id: number")]);
    assert!(!rows.iter().any(|r| r.kind == "function" && r.name == "get"));
}

#[test]
fn typescript_declarations_and_type_arguments() {
    let rows = extract(
        "sample.ts",
        "interface Box<T> extends Named {}\ntype Pair<A, B> = [A, B];\nconst enum Color { Red }\nnamespace Util {}\ndeclare module 'virtual:config' {}\nuse<Box<string>>(value);",
    );
    assert_eq!(row(&rows, "interface", "Box").generics, ["T"]);
    assert_eq!(
        row(&rows, "interface", "Box").extra["extends"],
        Value::List(vec!["Named".into()])
    );
    assert_eq!(row(&rows, "typeAlias", "Pair").generics, ["A", "B"]);
    assert_eq!(
        row(&rows, "enum", "Color").extra["const"],
        Value::Bool(true)
    );
    assert_eq!(row(&rows, "namespace", "Util").category, Category::Module);
    assert_eq!(
        row(&rows, "module", "virtual:config").category,
        Category::Module
    );
    assert_eq!(row(&rows, "call", "use").generics, ["Box<string>"]);
}

#[test]
fn positions_are_character_based_and_end_exclusive() {
    let rows = extract("sample.ts", "// café\n  ping('é');\n");
    let call = row(&rows, "call", "ping");
    assert_eq!(
        (call.line, call.column, call.end_line, call.end_column),
        (2, 3, 2, 12)
    );
    assert_eq!(call.text, "ping('é')");
}

#[test]
fn strings_and_comments_do_not_become_nodes() {
    let rows = extract("sample.js", "// fake()\nconst text = 'fake()';\nreal();");
    let calls: Vec<_> = rows
        .iter()
        .filter(|r| r.category == Category::Call)
        .map(|r| r.name.as_str())
        .collect();
    assert_eq!(calls, ["real"]);
}

fn nested_closures(depth: usize) -> String {
    let mut source = String::from("const root = () => {\n");
    for level in 0..depth {
        source.push_str(&format!("const level{level} = () => {{\n"));
    }
    source.push_str("sink('leaf');\n");
    for level in (0..depth).rev() {
        source.push_str(&format!("return level{level}();\n}};\n"));
    }
    source.push_str("return root;\n};\n");
    source
}

#[test]
fn nested_closures_preserve_names_spans_and_source_order() {
    let source = nested_closures(64);
    let rows = extract("nested.ts", &source);
    let variables: Vec<_> = rows.iter().filter(|r| r.kind == "variable").collect();
    let arrows: Vec<_> = rows.iter().filter(|r| r.kind == "arrow").collect();
    let calls: Vec<_> = rows.iter().filter(|r| r.kind == "call").collect();
    assert_eq!(variables.len(), 65);
    assert_eq!(arrows.len(), 65);
    assert_eq!(calls.len(), 65);
    assert_eq!(arrows.first().unwrap().name, "root");
    assert_eq!(arrows.last().unwrap().name, "level63");
    assert_eq!(calls.first().unwrap().name, "sink");
    assert_eq!(calls.last().unwrap().name, "level0");
    assert_eq!(calls.first().unwrap().args, [Value::from("leaf")]);
    for node in &rows {
        assert_eq!(node.text, source[node.start..node.end]);
    }

    let spans = JavaScript
        .extract_spans(Path::new("nested.ts"), &source)
        .unwrap();
    assert_eq!(spans.len(), rows.len());
    assert!(spans.iter().all(|node| node.text.is_empty()));
    assert!(spans.iter().zip(&rows).all(|(span, full)| {
        span.kind == full.kind
            && span.name == full.name
            && span.start == full.start
            && span.end == full.end
    }));
}

#[test]
fn closure_capture_and_nested_call_remain_queryable() {
    let source = "function outer(seed: number) {\n  const middle = (delta: number) => {\n    const inner = () => send(seed + delta);\n    return inner();\n  };\n  return middle(3);\n}";
    let rows = extract("closure.ts", source);
    assert_eq!(
        row(&rows, "function", "outer").args,
        [Value::from("seed: number")]
    );
    assert_eq!(
        row(&rows, "arrow", "middle").args,
        [Value::from("delta: number")]
    );
    assert_eq!(
        row(&rows, "arrow", "inner").text,
        "() => send(seed + delta)"
    );
    assert_eq!(
        row(&rows, "call", "send").args,
        [Value::from("seed + delta")]
    );
    assert_eq!(row(&rows, "call", "inner").line, 4);
    assert_eq!(row(&rows, "call", "middle").line, 6);
}

#[test]
fn query_materializes_nested_text_after_filter_with_and_without_cache() {
    let dir = std::env::temp_dir().join(format!(
        "sqlang-nested-query-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    let source = nested_closures(32);
    std::fs::write(dir.join("nested.ts"), &source).unwrap();
    let registry = Registry::new().register(JavaScript);

    let by_name = "SELECT call AS c FROM '*.ts' WHERE c.name = 'sink' LIMIT 1";
    let out = execute(by_name, &registry, &dir).unwrap();
    assert!(out.warnings.is_empty());
    assert_eq!(out.rows.len(), 1);
    assert_eq!(out.rows[0].text, "sink('leaf')");

    let by_text = "SELECT call AS c FROM '*.ts' WHERE c.text LIKE 'sink%' LIMIT 1";
    let out = execute(by_text, &registry, &dir).unwrap();
    assert_eq!(out.rows.len(), 1);
    assert_eq!(out.rows[0].name, "sink");
    let bracket_text = "SELECT call AS c FROM '*.ts' WHERE c['text'] LIKE 'sink%' LIMIT 1";
    assert_eq!(
        execute(bracket_text, &registry, &dir).unwrap().rows[0].name,
        "sink"
    );
    let ordered = execute(
        "SELECT call AS c FROM '*.ts' WHERE c.name LIKE 'level%' ORDER BY c.text DESC LIMIT 1",
        &registry,
        &dir,
    )
    .unwrap();
    assert!(ordered.rows[0].text.starts_with("level"));

    let cache = Cache::load(dir.join(".sqlangcache"), CacheStrategy::Metadata);
    let opts = Options::new(&dir).cache(&cache);
    let cold = execute_with(by_name, &registry, &opts).unwrap();
    let warm = execute_with(by_text, &registry, &opts).unwrap();
    assert_eq!(cold.rows[0].text, warm.rows[0].text);
    assert_eq!(cache.stats().hits, 1);
    std::fs::remove_dir_all(dir).unwrap();
}
