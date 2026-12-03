//! Kotlin backend using tree-sitter-kotlin-ng.
//!
//! Kind names follow docs/kinds.md: `fun` → function (top level / local) or
//! method (in a class / object body), `class` / `interface` / `enum class` /
//! `object` / `typealias`, `val` / `var` → property.

use std::collections::BTreeMap;
use std::path::Path;

use sqlang_core::{Category, CodeNode, KindDef, Language, LineIndex, Value};
use tree_sitter::Node;

pub struct Kotlin;

const KINDS: &[KindDef] = &[
    KindDef::new("call", Category::Call, "call: f(x), obj.m(x), T(x) (constructor calls too)"),
    KindDef::new("function", Category::Function, "fun at top level or local"),
    KindDef::new("method", Category::Function, "fun inside a class / object / interface body"),
    KindDef::new("constructor", Category::Function, "secondary constructor"),
    KindDef::new("lambda", Category::Function, "lambda { .. } or anonymous fun"),
    KindDef::new("class", Category::Type, "class (data / sealed / ... in extra.modifiers)"),
    KindDef::new("interface", Category::Type, "interface"),
    KindDef::new("enum", Category::Type, "enum class"),
    KindDef::new("object", Category::Type, "object declaration or companion object"),
    KindDef::new("typeAlias", Category::Type, "typealias X = .."),
    KindDef::new("property", Category::Variable, "val / var of a class, object or file (extra.mutable for var)"),
    KindDef::new("variable", Category::Variable, "local val / var inside a function or lambda"),
    KindDef::new("package", Category::Module, "package header"),
    KindDef::new("import", Category::Import, "import; name = last segment, extra.local = alias"),
];

const TEST_ANNOTATIONS: &[&str] = &["Test", "ParameterizedTest", "RepeatedTest", "TestFactory"];

fn category(kind: &str) -> Category {
    KINDS.iter().find(|k| k.name == kind).expect("kind declared in KINDS").category
}

impl Language for Kotlin {
    fn id(&self) -> &'static str {
        "kotlin"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["kt", "kts"]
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
            Some(n) => Err(format!("Kotlin syntax error near line {}", n.start_position().row + 1)),
            None => Ok(()),
        }
    }
    fn names_in_source(&self) -> bool {
        true
    }
}

fn parse(source: &str) -> Result<tree_sitter::Tree, String> {
    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&tree_sitter_kotlin_ng::LANGUAGE.into()).map_err(|e| e.to_string())?;
    parser.parse(source, None).ok_or_else(|| "Kotlin parser returned no tree".to_owned())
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

fn all(n: Node<'_>) -> Vec<Node<'_>> {
    let mut c = n.walk();
    n.children(&mut c).collect()
}

fn span(n: Node<'_>) -> (usize, usize) {
    (n.start_byte(), n.end_byte())
}

/// Inside a class / object / interface body (before any enclosing function)?
fn in_type_body(n: Node<'_>) -> bool {
    let mut p = n.parent();
    while let Some(x) = p {
        match x.kind() {
            "class_body" | "enum_class_body" => return true,
            "function_declaration" | "lambda_literal" | "anonymous_function" | "source_file" => return false,
            _ => p = x.parent(),
        }
    }
    false
}

fn literal(src: &str, n: Node<'_>) -> Value {
    // value_argument wraps the expression.
    let n = if n.kind() == "value_argument" { named(n).into_iter().last().unwrap_or(n) } else { n };
    let text = slice(src, n);
    match n.kind() {
        "boolean_literal" => Value::Bool(text == "true"),
        "null_literal" => Value::Null,
        "number_literal" | "float_literal" | "integer_literal" | "long_literal" | "real_literal" => text
            .trim_end_matches(|c: char| c.is_ascii_alphabetic())
            .replace('_', "")
            .parse::<f64>()
            .map_or_else(|_| text.into(), Value::Num),
        "string_literal" if !named(n).iter().any(|c| c.kind() == "interpolation") => {
            Value::Str(text.trim_matches('"').to_owned())
        }
        "lambda_literal" | "anonymous_function" | "annotated_lambda" | "callable_reference" => "<fn>".into(),
        _ => text.into(),
    }
}

struct Out<'s> {
    src: &'s str,
    path: &'s Path,
    lines: LineIndex<'s>,
    include_text: bool,
    rows: Vec<CodeNode>,
    /// Inner calls already merged into their trailing-lambda call.
    merged: std::collections::HashSet<(usize, usize)>,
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
            lang: "kotlin",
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

    /// Modifiers (data, sealed, suspend, public, ...) and annotations.
    fn modifiers(&self, n: Node<'_>, r: &mut Row) {
        let Some(m) = named(n).into_iter().find(|c| c.kind() == "modifiers") else { return };
        let mut words = Vec::new();
        let mut annotations = Vec::new();
        for k in named(m) {
            if k.kind() == "annotation" {
                let t = slice(self.src, k).trim_start_matches('@');
                let t = t.split(['(', ' ']).next().unwrap_or(t);
                let t = t.rsplit([':', '.']).next().unwrap_or(t);
                annotations.push(t.to_owned());
            } else {
                words.push(Value::Str(slice(self.src, k).to_owned()));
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

    fn decl(&self, kind: &'static str, n: Node<'_>, name: Option<Node<'_>>) -> Row {
        let mut r = Row {
            kind,
            start: n.start_byte(),
            end: n.end_byte(),
            name: name.map_or_else(|| "<anonymous>".to_owned(), |c| slice(self.src, c).to_owned()),
            name_span: name.map(span),
            stmt_span: Some(span(n)),
            ..Row::default()
        };
        if let Some(tp) = named(n).into_iter().find(|c| c.kind() == "type_parameters") {
            r.generics = named(tp).into_iter().map(|c| slice(self.src, c).to_owned()).collect();
        }
        self.modifiers(n, &mut r);
        if let Some(ds) = named(n).into_iter().find(|c| c.kind() == "delegation_specifiers") {
            let list = named(ds).into_iter().map(|d| Value::Str(slice(self.src, d).to_owned())).collect();
            r.extra.insert("extends".into(), Value::List(list));
        }
        r
    }

    fn class(&mut self, n: Node<'_>) {
        // `interface` / `enum class` / `class`: keyword tokens before the name.
        let toks: Vec<String> = all(n).into_iter().filter(|c| !c.is_named()).map(|c| slice(self.src, c).to_owned()).collect();
        let mods = named(n).into_iter().find(|c| c.kind() == "modifiers").map(|m| slice(self.src, m).to_owned()).unwrap_or_default();
        let kind = if toks.iter().any(|t| t == "interface") {
            "interface"
        } else if mods.split_whitespace().any(|w| w == "enum") || toks.iter().any(|t| t == "enum") {
            "enum"
        } else {
            "class"
        };
        let r = self.decl(kind, n, n.child_by_field_name("name"));
        self.push(r);
    }

    fn function(&mut self, n: Node<'_>) {
        let kind = if in_type_body(n) { "method" } else { "function" };
        let mut r = self.decl(kind, n, n.child_by_field_name("name"));
        if let Some(p) = named(n).into_iter().find(|c| c.kind() == "function_value_parameters") {
            r.args = named(p).into_iter().filter(|c| c.kind() == "parameter").map(|c| Value::Str(slice(self.src, c).to_owned())).collect();
        }
        // Return type: a `type` child after the parameter list.
        let kids = named(n);
        if let Some(pos) = kids.iter().position(|c| c.kind() == "function_value_parameters")
            && let Some(t) = kids[pos + 1..].iter().find(|c| matches!(c.kind(), "type" | "user_type" | "nullable_type"))
        {
            r.extra.insert("returns".into(), Value::Str(slice(self.src, *t).to_owned()));
        }
        if r.extra.get("modifiers").is_some_and(|m| matches!(m, Value::List(l) if l.iter().any(|w| *w == Value::from("suspend")))) {
            r.extra.insert("suspend".into(), Value::Bool(true));
        }
        self.push(r);
    }

    fn property(&mut self, n: Node<'_>) {
        let var = named(n).into_iter().find(|c| c.kind() == "variable_declaration");
        let name = var.and_then(|v| named(v).into_iter().find(|c| c.kind() == "identifier"));
        // Members and top-level declarations are properties; locals are variables.
        let top = n.parent().is_some_and(|p| p.kind() == "source_file");
        let kind = if in_type_body(n) || top { "property" } else { "variable" };
        let mut r = self.decl(kind, n, name);
        if all(n).iter().any(|c| !c.is_named() && slice(self.src, *c) == "var") {
            r.extra.insert("mutable".into(), Value::Bool(true));
        }
        if let Some(t) = var.and_then(|v| named(v).into_iter().find(|c| c.kind() != "identifier")) {
            r.extra.insert("type".into(), Value::Str(slice(self.src, t).to_owned()));
        }
        self.push(r);
    }

    fn call(&mut self, n: Node<'_>) {
        if self.merged.contains(&span(n)) {
            return;
        }
        let mut kids = named(n);
        // `f(1, 2) { .. }` parses as call(call(f, (1, 2)), lambda): one call,
        // args [1, 2, <fn>], like a callback argument in other languages.
        if let Some(inner) = kids.first().copied().filter(|c| c.kind() == "call_expression")
            && kids[1..].iter().all(|k| matches!(k.kind(), "annotated_lambda" | "lambda_literal"))
        {
            self.merged.insert(span(inner));
            let trailing: Vec<Node<'_>> = kids[1..].to_vec();
            kids = named(inner);
            kids.extend(trailing);
        }
        let Some(callee) = kids.first().copied() else { return };
        // `a.b.m(x)`: the method is the last identifier of the navigation.
        let method = if callee.kind() == "navigation_expression" {
            named(callee).into_iter().rev().find(|c| c.kind() == "identifier")
        } else {
            None
        };
        let mut r = Row {
            kind: "call",
            start: n.start_byte(),
            end: n.end_byte(),
            name: slice(self.src, callee).to_owned(),
            name_span: Some(span(method.unwrap_or(callee))),
            // A call directly in a block / file is a statement of its own.
            stmt_span: n.parent().filter(|p| matches!(p.kind(), "block" | "source_file" | "statements")).map(|_| span(n)),
            ..Row::default()
        };
        if let Some(m) = method {
            r.extra.insert("method".into(), Value::Str(slice(self.src, m).to_owned()));
        }
        for k in &kids[1..] {
            match k.kind() {
                "value_arguments" => r.args.extend(named(*k).into_iter().map(|a| literal(self.src, a))),
                "annotated_lambda" | "lambda_literal" => r.args.push("<fn>".into()),
                "type_arguments" => r.generics = named(*k).into_iter().map(|c| slice(self.src, c).to_owned()).collect(),
                _ => {}
            }
        }
        self.push(r);
    }

    fn import(&mut self, n: Node<'_>) {
        let kids = named(n);
        let Some(q) = kids.iter().find(|c| matches!(c.kind(), "qualified_identifier" | "identifier")).copied() else { return };
        let full = slice(self.src, q).to_owned();
        let wildcard = slice(self.src, n).trim_end().ends_with(".*");
        let last = named(q).into_iter().rev().find(|c| c.kind() == "identifier").unwrap_or(q);
        let alias = kids.iter().skip_while(|c| **c != q).nth(1).copied();
        let mut r = Row {
            kind: "import",
            start: n.start_byte(),
            end: n.end_byte(),
            name: if wildcard { "*".to_owned() } else { slice(self.src, last).to_owned() },
            name_span: (!wildcard).then(|| span(last)),
            stmt_span: Some(span(n)),
            ..Row::default()
        };
        r.extra.insert("path".into(), Value::Str(if wildcard { format!("{full}.*") } else { full }));
        if let Some(a) = alias {
            r.extra.insert("local".into(), Value::Str(slice(self.src, a).to_owned()));
        }
        self.push(r);
    }
}

fn collect(path: &Path, source: &str, include_text: bool) -> Result<Vec<CodeNode>, String> {
    let tree = parse(source)?;
    let mut out = Out { src: source, path, lines: LineIndex::new(source), include_text, rows: Vec::new(), merged: Default::default() };
    let mut stack = vec![tree.root_node()];
    while let Some(n) = stack.pop() {
        match n.kind() {
            "class_declaration" => out.class(n),
            "object_declaration" => {
                let r = out.decl("object", n, n.child_by_field_name("name"));
                out.push(r);
            }
            "companion_object" => {
                let mut r = out.decl("object", n, n.child_by_field_name("name"));
                // Unnamed `companion object {}`: Kotlin calls it `Companion`, but that
                // word is not in the source, and names must be (prefilter / index).
                if r.name == "<anonymous>" {
                    r.name = "<companion>".into();
                }
                r.extra.insert("companion".into(), Value::Bool(true));
                out.push(r);
            }
            "type_alias" => {
                let r = out.decl("typeAlias", n, n.child_by_field_name("type"));
                out.push(r);
            }
            "function_declaration" => out.function(n),
            "secondary_constructor" => {
                let mut r = out.decl("constructor", n, None);
                r.name = "constructor".into();
                if let Some(p) = named(n).into_iter().find(|c| c.kind() == "function_value_parameters") {
                    r.args = named(p).into_iter().filter(|c| c.kind() == "parameter").map(|c| Value::Str(slice(source, c).to_owned())).collect();
                }
                out.push(r);
            }
            "lambda_literal" | "anonymous_function" => {
                let r = Row { kind: "lambda", start: n.start_byte(), end: n.end_byte(), name: "<anonymous>".into(), ..Row::default() };
                out.push(r);
            }
            "property_declaration" => out.property(n),
            "call_expression" => out.call(n),
            "import" => out.import(n),
            "package_header" => {
                if let Some(q) = named(n).into_iter().next() {
                    let r = Row { kind: "package", start: n.start_byte(), end: n.end_byte(), name: slice(source, q).to_owned(), ..Row::default() };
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
