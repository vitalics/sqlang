//! Java backend using tree-sitter's Java grammar.
//!
//! Kind names follow docs/kinds.md. Annotations and modifiers are children of
//! declarations, so a declaration's span already includes `@Test public`,
//! and DELETE removes them with it.

use std::collections::BTreeMap;
use std::path::Path;

use sqlang_core::{Category, CodeNode, KindDef, Language, LineIndex, Value};
use tree_sitter::Node;

pub struct Java;

const KINDS: &[KindDef] = &[
    KindDef::new("call", Category::Call, "method invocation: f(x), obj.m(x), T.m(x)"),
    KindDef::new("new", Category::Call, "object creation: new T(x)"),
    KindDef::new("method", Category::Function, "method declaration"),
    KindDef::new("constructor", Category::Function, "constructor"),
    KindDef::new("lambda", Category::Function, "lambda: x -> .."),
    KindDef::new("class", Category::Type, "class"),
    KindDef::new("interface", Category::Type, "interface"),
    KindDef::new("enum", Category::Type, "enum"),
    KindDef::new("record", Category::Type, "record"),
    KindDef::new("annotationType", Category::Type, "@interface declaration"),
    KindDef::new("field", Category::Variable, "field"),
    KindDef::new("variable", Category::Variable, "local variable"),
    KindDef::new("package", Category::Module, "package declaration"),
    KindDef::new("import", Category::Import, "import; name = last segment, extra.path = full name"),
];

/// Annotation names that mark a test method (JUnit 4 / 5, TestNG).
const TEST_ANNOTATIONS: &[&str] = &["Test", "ParameterizedTest", "RepeatedTest", "TestFactory", "TestTemplate"];

fn category(kind: &str) -> Category {
    KINDS.iter().find(|k| k.name == kind).expect("kind declared in KINDS").category
}

impl Language for Java {
    fn id(&self) -> &'static str {
        "java"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["java"]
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
    fn check(&self, _path: &Path, source: &str) -> Result<(), String> {
        let tree = parse(source)?;
        match first_error(tree.root_node()) {
            Some(n) => Err(format!("Java syntax error near line {}", n.start_position().row + 1)),
            None => Ok(()),
        }
    }
    fn names_in_source(&self) -> bool {
        true
    }
}

fn parse(source: &str) -> Result<tree_sitter::Tree, String> {
    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&tree_sitter_java::LANGUAGE.into()).map_err(|e| e.to_string())?;
    parser.parse(source, None).ok_or_else(|| "Java parser returned no tree".to_owned())
}

fn first_error(node: Node<'_>) -> Option<Node<'_>> {
    if node.is_error() || node.is_missing() {
        return Some(node);
    }
    if !node.has_error() {
        return None;
    }
    let mut cursor = node.walk();
    let kids: Vec<_> = node.children(&mut cursor).collect();
    kids.into_iter().find_map(first_error)
}

fn slice<'a>(src: &'a str, n: Node<'_>) -> &'a str {
    &src[n.start_byte()..n.end_byte()]
}

fn named(n: Node<'_>) -> Vec<Node<'_>> {
    let mut c = n.walk();
    n.named_children(&mut c).collect()
}

fn span(n: Node<'_>) -> (usize, usize) {
    (n.start_byte(), n.end_byte())
}

/// `a.b.C` → `C`.
fn last_segment(src: &str, n: Node<'_>) -> String {
    slice(src, n).rsplit('.').next().unwrap_or("").to_owned()
}

fn literal(src: &str, n: Node<'_>) -> Value {
    let text = slice(src, n);
    match n.kind() {
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        "null_literal" => Value::Null,
        "decimal_integer_literal" | "decimal_floating_point_literal" => text
            .trim_end_matches(|c: char| c.is_ascii_alphabetic())
            .replace('_', "")
            .parse::<f64>()
            .map_or_else(|_| text.into(), Value::Num),
        "string_literal" => Value::Str(text.trim_matches('"').to_owned()),
        "lambda_expression" | "method_reference" => "<fn>".into(),
        _ => text.into(),
    }
}

struct Out<'s> {
    src: &'s str,
    path: &'s Path,
    lines: LineIndex<'s>,
    include_text: bool,
    rows: Vec<CodeNode>,
}

#[derive(Default)]
struct Row {
    kind: &'static str,
    start: usize,
    end: usize,
    name: String,
    name_span: Option<(usize, usize)>,
    stmt_span: Option<(usize, usize)>,
    args: Vec<Value>,
    generics: Vec<String>,
    extra: BTreeMap<String, Value>,
}

impl Out<'_> {
    fn push(&mut self, r: Row) {
        let (line, column) = self.lines.position(r.start);
        let (end_line, end_column) = self.lines.position(r.end);
        self.rows.push(CodeNode {
            kind: r.kind,
            category: category(r.kind),
            lang: "java",
            name: r.name,
            args: r.args,
            generics: r.generics,
            text: if self.include_text { self.src[r.start..r.end].to_owned() } else { String::new() },
            file: self.path.to_path_buf(),
            start: r.start,
            end: r.end,
            name_span: r.name_span,
            stmt_span: r.stmt_span,
            line,
            column,
            end_line,
            end_column,
            meta: BTreeMap::new(),
            extra: r.extra,
        });
    }

    /// Modifiers and annotations of a declaration into `extra`.
    fn modifiers(&self, n: Node<'_>, r: &mut Row) {
        let Some(m) = named(n).into_iter().find(|c| c.kind() == "modifiers") else { return };
        let mut words = Vec::new();
        let mut annotations = Vec::new();
        let mut c = m.walk();
        for k in m.children(&mut c) {
            match k.kind() {
                "marker_annotation" | "annotation" => {
                    if let Some(name) = k.child_by_field_name("name") {
                        annotations.push(last_segment(self.src, name));
                    }
                }
                _ => words.push(Value::Str(slice(self.src, k).to_owned())),
            }
        }
        if !words.is_empty() {
            r.extra.insert("modifiers".into(), Value::List(words));
        }
        if !annotations.is_empty() {
            if annotations.iter().any(|a| TEST_ANNOTATIONS.contains(&a.as_str())) {
                r.extra.insert("test".into(), Value::Bool(true));
            }
            r.extra.insert("annotations".into(), Value::List(annotations.into_iter().map(Value::Str).collect()));
        }
    }

    fn decl(&self, kind: &'static str, n: Node<'_>) -> Row {
        let name = n.child_by_field_name("name");
        let mut r = Row {
            kind,
            start: n.start_byte(),
            end: n.end_byte(),
            name: name.map_or_else(|| "<anonymous>".to_owned(), |c| slice(self.src, c).to_owned()),
            name_span: name.map(span),
            stmt_span: Some(span(n)),
            ..Row::default()
        };
        if let Some(tp) = n.child_by_field_name("type_parameters") {
            r.generics = named(tp).into_iter().map(|c| slice(self.src, c).to_owned()).collect();
        }
        self.modifiers(n, &mut r);
        if let Some(s) = n.child_by_field_name("superclass") {
            let t = named(s).into_iter().next().map_or_else(|| slice(self.src, s).to_owned(), |t| slice(self.src, t).to_owned());
            r.extra.insert("extends".into(), Value::Str(t));
        }
        let ifaces = n
            .child_by_field_name("interfaces")
            .or_else(|| named(n).into_iter().find(|c| c.kind() == "extends_interfaces"));
        if let Some(i) = ifaces {
            let list: Vec<Value> = named(i)
                .into_iter()
                .flat_map(named)
                .map(|t| Value::Str(slice(self.src, t).to_owned()))
                .collect();
            let key = if n.kind() == "interface_declaration" { "extends" } else { "implements" };
            r.extra.insert(key.into(), Value::List(list));
        }
        if let Some(t) = n.child_by_field_name("type") {
            r.extra.insert("type".into(), Value::Str(slice(self.src, t).to_owned()));
        }
        r
    }

    fn callable(&mut self, kind: &'static str, n: Node<'_>) {
        let mut r = self.decl(kind, n);
        if let Some(p) = n.child_by_field_name("parameters") {
            r.args = named(p).into_iter().map(|c| Value::Str(slice(self.src, c).to_owned())).collect();
        }
        self.push(r);
    }

    /// `int a = 1, b;`: one row per declarator; deletable only when alone.
    fn declarators(&mut self, kind: &'static str, n: Node<'_>) {
        let mut cursor = n.walk();
        let decls: Vec<_> = n.children_by_field_name("declarator", &mut cursor).collect();
        let single = decls.len() == 1;
        let base = self.decl(kind, n);
        for d in decls {
            let name = d.child_by_field_name("name");
            let r = Row {
                kind,
                start: d.start_byte(),
                end: d.end_byte(),
                name: name.map_or_else(|| "<anonymous>".to_owned(), |c| slice(self.src, c).to_owned()),
                name_span: name.map(span),
                stmt_span: single.then(|| span(n)),
                extra: base.extra.clone(),
                ..Row::default()
            };
            self.push(r);
        }
    }

    fn statement_of(n: Node<'_>) -> Option<(usize, usize)> {
        n.parent().filter(|p| p.kind() == "expression_statement" && p.named_child_count() == 1).map(span)
    }

    fn call(&mut self, n: Node<'_>) {
        let Some(name) = n.child_by_field_name("name") else { return };
        let start = n.child_by_field_name("object").map_or(name.start_byte(), |o| o.start_byte());
        let mut r = Row {
            kind: "call",
            start: n.start_byte(),
            end: n.end_byte(),
            name: self.src[start..name.end_byte()].to_owned(),
            // `obj.m(x)`: SET name renames only `m`.
            name_span: Some(span(name)),
            stmt_span: Self::statement_of(n),
            ..Row::default()
        };
        r.extra.insert("method".into(), Value::Str(slice(self.src, name).to_owned()));
        if let Some(a) = n.child_by_field_name("arguments") {
            r.args = named(a).into_iter().map(|c| literal(self.src, c)).collect();
        }
        if let Some(ta) = n.child_by_field_name("type_arguments") {
            r.generics = named(ta).into_iter().map(|c| slice(self.src, c).to_owned()).collect();
        }
        self.push(r);
    }

    fn new_object(&mut self, n: Node<'_>) {
        let Some(t) = n.child_by_field_name("type") else { return };
        let mut r = Row {
            kind: "new",
            start: n.start_byte(),
            end: n.end_byte(),
            name: slice(self.src, t).to_owned(),
            name_span: None, // renaming a type is a type rename
            stmt_span: Self::statement_of(n),
            ..Row::default()
        };
        if let Some(a) = n.child_by_field_name("arguments") {
            r.args = named(a).into_iter().map(|c| literal(self.src, c)).collect();
        }
        self.push(r);
    }

    fn import(&mut self, n: Node<'_>) {
        let Some(target) = named(n).into_iter().find(|c| matches!(c.kind(), "identifier" | "scoped_identifier")) else {
            return;
        };
        let full = slice(self.src, target).to_owned();
        let text = slice(self.src, n);
        let wildcard = named(n).iter().any(|c| c.kind() == "asterisk");
        let name_node = if target.kind() == "scoped_identifier" { target.child_by_field_name("name") } else { Some(target) };
        let mut r = Row {
            kind: "import",
            start: n.start_byte(),
            end: n.end_byte(),
            name: if wildcard { "*".to_owned() } else { last_segment(self.src, target) },
            name_span: if wildcard { None } else { name_node.map(span) },
            stmt_span: Some(span(n)),
            ..Row::default()
        };
        r.extra.insert("path".into(), Value::Str(if wildcard { format!("{full}.*") } else { full }));
        if text.starts_with("import static") {
            r.extra.insert("static".into(), Value::Bool(true));
        }
        self.push(r);
    }
}

fn collect(path: &Path, source: &str, include_text: bool) -> Result<Vec<CodeNode>, String> {
    let tree = parse(source)?;
    let mut out = Out { src: source, path, lines: LineIndex::new(source), include_text, rows: Vec::new() };
    let mut stack = vec![tree.root_node()];
    while let Some(n) = stack.pop() {
        match n.kind() {
            "class_declaration" => {
                let r = out.decl("class", n);
                out.push(r);
            }
            "interface_declaration" => {
                let r = out.decl("interface", n);
                out.push(r);
            }
            "enum_declaration" => {
                let r = out.decl("enum", n);
                out.push(r);
            }
            "record_declaration" => out.callable("record", n),
            "annotation_type_declaration" => {
                let r = out.decl("annotationType", n);
                out.push(r);
            }
            "method_declaration" => out.callable("method", n),
            "constructor_declaration" | "compact_constructor_declaration" => out.callable("constructor", n),
            "lambda_expression" => {
                let mut r = Row { kind: "lambda", start: n.start_byte(), end: n.end_byte(), name: "<anonymous>".into(), ..Row::default() };
                if let Some(p) = n.child_by_field_name("parameters") {
                    r.args = vec![Value::Str(slice(source, p).to_owned())];
                }
                out.push(r);
            }
            "field_declaration" => out.declarators("field", n),
            "local_variable_declaration" => out.declarators("variable", n),
            "method_invocation" => out.call(n),
            "object_creation_expression" => out.new_object(n),
            "import_declaration" => out.import(n),
            "package_declaration" => {
                if let Some(id) = named(n).into_iter().find(|c| matches!(c.kind(), "identifier" | "scoped_identifier")) {
                    let r = Row {
                        kind: "package",
                        start: n.start_byte(),
                        end: n.end_byte(),
                        name: slice(source, id).to_owned(),
                        ..Row::default()
                    };
                    out.push(r);
                }
            }
            _ => {}
        }
        let mut next = named(n);
        next.reverse();
        stack.extend(next);
    }
    Ok(out.rows)
}
