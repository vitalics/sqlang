//! Python backend using tree-sitter's Python grammar.

use std::collections::BTreeMap;
use std::path::Path;

use sqlang_core::{Category, CodeNode, KindDef, Language, LineIndex, Value, attached_doc_span, starts_doc_comment};
use tree_sitter::Node;

pub struct Python;

const KINDS: &[KindDef] = &[
    KindDef::new("call", Category::Call, "Python call expression"),
    KindDef::new(
        "function",
        Category::Function,
        "Python function or async function",
    ),
    KindDef::new(
        "method",
        Category::Function,
        "function defined directly in a class",
    ),
    KindDef::new("lambda", Category::Function, "Python lambda"),
    KindDef::new("class", Category::Type, "Python class"),
    KindDef::new("variable", Category::Variable, "Python assignment"),
    KindDef::new("import", Category::Import, "one imported name: import a.b as c, from m import x as y"),
];

impl Language for Python {
    fn id(&self) -> &'static str {
        "py"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["py", "pyi"]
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
    /// Names are identifiers / dotted paths sliced from the source.
    fn names_in_source(&self) -> bool {
        true
    }
    fn extract_spans(&self, path: &Path, source: &str) -> Result<Vec<CodeNode>, String> {
        collect(path, source, false)
    }

    fn starts_with_doc_comment(&self, source: &str) -> bool {
        starts_doc_comment(source, &["#"], &[])
    }

    fn leading_doc_span(&self, source: &str, stmt_start: usize) -> Option<usize> {
        attached_doc_span(source, stmt_start, &["#"], &[])
    }
}

fn slice<'a>(source: &'a str, node: Node<'_>) -> &'a str {
    &source[node.start_byte()..node.end_byte()]
}

fn children(node: Node<'_>) -> Vec<Node<'_>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).collect()
}

fn method(node: Node<'_>) -> bool {
    let mut parent = node.parent();
    if parent.is_some_and(|p| p.kind() == "decorated_definition") {
        parent = parent.unwrap().parent();
    }
    parent.is_some_and(|p| {
        p.kind() == "block"
            && p.parent()
                .is_some_and(|owner| owner.kind() == "class_definition")
    })
}

fn value(source: &str, node: Node<'_>) -> Value {
    let text = slice(source, node);
    match node.kind() {
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        "none" => Value::Null,
        "integer" | "float" => text
            .replace('_', "")
            .parse::<f64>()
            .map_or_else(|_| text.into(), Value::Num),
        "string" if text.len() >= 2 => {
            let body = text
                .strip_prefix(['\'', '"'])
                .and_then(|s| s.strip_suffix(['\'', '"']));
            body.map_or_else(
                || text.into(),
                |s| {
                    s.replace("\\n", "\n")
                        .replace("\\t", "\t")
                        .replace("\\'", "'")
                        .replace("\\\"", "\"")
                        .into()
                },
            )
        }
        "lambda" => "<fn>".into(),
        _ => text.into(),
    }
}

/// `import a.b as c, d` / `from m import x as y, z`: one row per name.
/// `name` is the imported name (`a.b`, `x`), `extra.local` the alias.
fn import_rows(path: &Path, source: &str, lines: &LineIndex, node: Node<'_>, include_text: bool, out: &mut Vec<CodeNode>) {
    let from = node.kind() == "import_from_statement";
    let module = node.child_by_field_name("module_name").map(|m| slice(source, m).to_owned());
    let mut cursor = node.walk();
    let names: Vec<Node<'_>> = node.children_by_field_name("name", &mut cursor).collect();
    let single = names.len() == 1;
    for item in names {
        let (name_node, alias) = match item.kind() {
            "aliased_import" => (item.child_by_field_name("name"), item.child_by_field_name("alias")),
            _ => (Some(item), None),
        };
        let Some(name_node) = name_node else { continue };
        let (start, end) = (item.start_byte(), item.end_byte());
        let (line, column) = lines.position(start);
        let (end_line, end_column) = lines.position(end);
        let mut extra = BTreeMap::new();
        if let Some(a) = alias {
            extra.insert("local".to_owned(), Value::from(slice(source, a)));
        }
        if let Some(m) = &module {
            extra.insert("module".to_owned(), Value::from(m.as_str()));
        }
        if from {
            extra.insert("from".to_owned(), Value::Bool(true));
        }
        out.push(CodeNode {
            kind: "import",
            category: Category::Import,
            lang: "py",
            name: slice(source, name_node).to_owned(),
            args: Vec::new(),
            generics: Vec::new(),
            text: if include_text { source[start..end].to_owned() } else { String::new() },
            file: path.to_path_buf(),
            start,
            end,
            name_span: Some((name_node.start_byte(), name_node.end_byte())),
            // One name: DELETE removes the whole import line.
            stmt_span: single.then(|| (node.start_byte(), node.end_byte())),
            line,
            column,
            end_line,
            end_column,
            meta: BTreeMap::new(),
            extra,
        });
    }
}

fn collect(path: &Path, source: &str, include_text: bool) -> Result<Vec<CodeNode>, String> {
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&tree_sitter_python::LANGUAGE.into())
        .map_err(|e| e.to_string())?;
    let tree = parser
        .parse(source, None)
        .ok_or("Python parser returned no tree")?;
    if tree.root_node().has_error() {
        return Err("Python syntax error".into());
    }
    let lines = LineIndex::new(source);
    let mut out = Vec::new();
    let mut stack = vec![tree.root_node()];
    while let Some(node) = stack.pop() {
        if matches!(node.kind(), "import_statement" | "import_from_statement") {
            import_rows(path, source, &lines, node, include_text, &mut out);
            continue;
        }
        let kind = match node.kind() {
            "call" => Some("call"),
            "function_definition" => Some(if method(node) { "method" } else { "function" }),
            "lambda" => Some("lambda"),
            "class_definition" => Some("class"),
            "assignment" => Some("variable"),
            _ => None,
        };
        if let Some(kind) = kind {
            let category = KINDS.iter().find(|k| k.name == kind).unwrap().category;
            let name_node = match kind {
                "call" => node.child_by_field_name("function"),
                "function" | "method" | "class" => node.child_by_field_name("name"),
                "variable" => node.child_by_field_name("left"),
                _ => None,
            };
            let name =
                name_node.map_or_else(|| "<anonymous>".to_owned(), |n| slice(source, n).to_owned());
            let args = match kind {
                "call" => node
                    .child_by_field_name("arguments")
                    .map_or_else(Vec::new, |n| {
                        children(n).into_iter().map(|n| value(source, n)).collect()
                    }),
                "function" | "method" | "lambda" => node
                    .child_by_field_name("parameters")
                    .map_or_else(Vec::new, |n| {
                        children(n)
                            .into_iter()
                            .map(|n| Value::from(slice(source, n)))
                            .collect()
                    }),
                _ => Vec::new(),
            };
            let generics = node
                .child_by_field_name("type_parameters")
                .map_or_else(Vec::new, |n| {
                    children(n)
                        .into_iter()
                        .map(|n| slice(source, n).to_owned())
                        .collect()
                });
            let method_node = name_node
                .filter(|n| kind == "call" && n.kind() == "attribute")
                .and_then(|n| n.child_by_field_name("attribute"));
            let mut extra = BTreeMap::new();
            if let Some(m) = method_node {
                extra.insert("method".to_owned(), Value::from(slice(source, m)));
            }
            // pytest / unittest: `def test_x` (also methods of `class TestX`).
            if matches!(kind, "function" | "method")
                && name_node.is_some_and(|n| slice(source, n).starts_with("test"))
            {
                extra.insert("test".to_owned(), Value::Bool(true));
            }
            if matches!(kind, "function" | "method" | "class") {
                // `@app.get("/")`, `@pytest.mark.slow` → ["app.get(\"/\")", "pytest.mark.slow"]
                if let Some(p) = node.parent().filter(|p| p.kind() == "decorated_definition") {
                    let decorators: Vec<Value> = children(p)
                        .into_iter()
                        .filter(|d| d.kind() == "decorator")
                        .map(|d| Value::from(slice(source, d).trim_start_matches('@').trim()))
                        .collect();
                    if !decorators.is_empty() {
                        extra.insert("decorators".to_owned(), Value::List(decorators));
                    }
                }
            }
            if matches!(kind, "function" | "method") {
                let mut c = node.walk();
                if node.children(&mut c).any(|k| k.kind() == "async") {
                    extra.insert("async".to_owned(), Value::Bool(true));
                }
                if let Some(r) = node.child_by_field_name("return_type") {
                    extra.insert("returns".to_owned(), Value::from(slice(source, r)));
                }
            }
            if kind == "class"
                && let Some(sup) = node.child_by_field_name("superclasses")
            {
                let bases: Vec<Value> = children(sup)
                    .into_iter()
                    .filter(|b| b.kind() != "keyword_argument") // metaclass=...
                    .map(|b| Value::from(slice(source, b)))
                    .collect();
                if !bases.is_empty() {
                    extra.insert("extends".to_owned(), Value::List(bases));
                }
            }
            let start = node.start_byte();
            let end = node.end_byte();
            let (line, column) = lines.position(start);
            let (end_line, end_column) = lines.position(end);
            let parent = node.parent();
            let statement = parent
                .filter(|p| {
                    (matches!(kind, "function" | "method" | "class")
                        && p.kind() == "decorated_definition")
                        || (kind == "variable" && p.kind() == "expression_statement")
                })
                .unwrap_or(node);
            out.push(CodeNode {
                kind,
                category,
                lang: "py",
                name,
                args,
                generics,
                text: if include_text {
                    source[start..end].to_owned()
                } else {
                    String::new()
                },
                file: path.to_path_buf(),
                start,
                end,
                // `obj.svc.m(x)`: SET name renames only `m`, never the receiver.
                name_span: method_node
                    .or(name_node.filter(|n| n.kind() == "identifier"))
                    .map(|n| (n.start_byte(), n.end_byte())),
                stmt_span: if kind == "call" {
                    // `foo()` as a statement on its own is deletable.
                    parent
                        .filter(|p| p.kind() == "expression_statement" && p.named_child_count() == 1)
                        .map(|p| (p.start_byte(), p.end_byte()))
                } else if kind == "lambda"
                    || (kind == "variable"
                        && !parent.is_some_and(|p| p.kind() == "expression_statement"))
                {
                    None
                } else {
                    Some((statement.start_byte(), statement.end_byte()))
                },
                line,
                column,
                end_line,
                end_column,
                meta: BTreeMap::new(),
                extra,
            });
        }
        let mut next = children(node);
        next.reverse();
        stack.extend(next);
    }
    Ok(out)
}
