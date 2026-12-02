//! C# backend using tree-sitter's C# grammar.
//!
//! Kind names follow docs/kinds.md. Attributes and modifiers are children of
//! declarations in this grammar, so a declaration's span already includes
//! `[Fact] public static`, and DELETE removes them with it.

use std::collections::BTreeMap;
use std::path::Path;

use sqlang_core::{Category, CodeNode, KindDef, Language, LineIndex, Value};
use tree_sitter::Node;

pub struct CSharp;

const KINDS: &[KindDef] = &[
    KindDef::new("call", Category::Call, "invocation: F(x), obj.M(x), T.M<U>(x)"),
    KindDef::new("function", Category::Function, "local function"),
    KindDef::new("method", Category::Function, "method declaration"),
    KindDef::new("constructor", Category::Function, "constructor"),
    KindDef::new("lambda", Category::Function, "lambda: x => .."),
    KindDef::new("destructor", Category::Function, "finalizer: ~T()"),
    KindDef::new("operator", Category::Function, "operator + / implicit / explicit; name = 'operator +'"),
    KindDef::new("indexer", Category::Function, "indexer: this[int i]; name = 'this'"),
    KindDef::new("class", Category::Type, "class"),
    KindDef::new("struct", Category::Type, "struct"),
    KindDef::new("interface", Category::Type, "interface"),
    KindDef::new("enum", Category::Type, "enum"),
    KindDef::new("record", Category::Type, "record / record struct"),
    KindDef::new("delegate", Category::Type, "delegate type"),
    KindDef::new("variable", Category::Variable, "local variable"),
    KindDef::new("field", Category::Variable, "field"),
    KindDef::new("property", Category::Variable, "property"),
    KindDef::new("event", Category::Variable, "event field or event with accessors"),
    KindDef::new("namespace", Category::Module, "namespace (block or file-scoped)"),
    KindDef::new("import", Category::Import, "using directive; name = namespace or alias"),
];

/// Attribute names that mark a test method (xUnit, NUnit, MSTest).
const TEST_ATTRS: &[&str] = &["Fact", "Theory", "Test", "TestCase", "TestMethod", "DataTestMethod"];

fn category(kind: &str) -> Category {
    KINDS.iter().find(|k| k.name == kind).expect("kind declared in KINDS").category
}

impl Language for CSharp {
    fn id(&self) -> &'static str {
        "csharp"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["cs", "csx"]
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
            Some(n) => Err(format!("C# syntax error near line {}", n.start_position().row + 1)),
            None => Ok(()),
        }
    }
    fn names_in_source(&self) -> bool {
        true
    }
}

fn parse(source: &str) -> Result<tree_sitter::Tree, String> {
    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&tree_sitter_c_sharp::LANGUAGE.into()).map_err(|e| e.to_string())?;
    parser.parse(source, None).ok_or_else(|| "C# parser returned no tree".to_owned())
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

/// `Foo.Bar.Baz` / `Bar<T>` → the rightmost simple name node.
fn last_name(n: Node<'_>) -> Node<'_> {
    match n.kind() {
        "member_access_expression" | "qualified_name" => n.child_by_field_name("name").map_or(n, last_name),
        "generic_name" => named(n).into_iter().find(|c| c.kind() == "identifier").unwrap_or(n),
        _ => n,
    }
}

fn literal(src: &str, n: Node<'_>) -> Value {
    // Arguments wrap their expression: `argument` → child expression.
    let n = if n.kind() == "argument" { named(n).into_iter().last().unwrap_or(n) } else { n };
    let text = slice(src, n);
    match n.kind() {
        "boolean_literal" => Value::Bool(text == "true"),
        "null_literal" => Value::Null,
        "integer_literal" | "real_literal" => text
            .trim_end_matches(|c: char| c.is_ascii_alphabetic())
            .replace('_', "")
            .parse::<f64>()
            .map_or_else(|_| text.into(), Value::Num),
        "string_literal" | "verbatim_string_literal" | "raw_string_literal" => {
            Value::Str(text.trim_start_matches('@').trim_matches('"').to_owned())
        }
        "lambda_expression" | "anonymous_method_expression" => "<fn>".into(),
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
            lang: "csharp",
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

    /// A declaration row: name, generics, modifiers, attributes, base types.
    fn decl(&self, kind: &'static str, n: Node<'_>) -> Row {
        let name = n.child_by_field_name("name");
        let mut r = Row {
            kind,
            start: n.start_byte(),
            end: n.end_byte(),
            name: name.map_or_else(|| "<anonymous>".to_owned(), |c| slice(self.src, c).to_owned()),
            name_span: name.filter(|c| c.kind() == "identifier").map(span),
            stmt_span: Some(span(n)),
            ..Row::default()
        };
        let kids = named(n);
        if let Some(tp) = n.child_by_field_name("type_parameters").or_else(|| kids.iter().copied().find(|c| c.kind() == "type_parameter_list")) {
            r.generics = named(tp).into_iter().map(|c| slice(self.src, c).to_owned()).collect();
        }
        let modifiers: Vec<Value> =
            kids.iter().filter(|c| c.kind() == "modifier").map(|c| Value::Str(slice(self.src, *c).to_owned())).collect();
        if !modifiers.is_empty() {
            r.extra.insert("modifiers".into(), Value::List(modifiers));
        }
        let attrs: Vec<Node<'_>> = kids
            .iter()
            .filter(|c| c.kind() == "attribute_list")
            .flat_map(|l| named(*l))
            .filter(|a| a.kind() == "attribute")
            .collect();
        if !attrs.is_empty() {
            let names: Vec<String> = attrs
                .iter()
                .filter_map(|a| a.child_by_field_name("name"))
                .map(|nm| slice(self.src, last_name(nm)).trim_end_matches("Attribute").to_owned())
                .collect();
            if names.iter().any(|a| TEST_ATTRS.contains(&a.as_str())) {
                r.extra.insert("test".into(), Value::Bool(true));
            }
            r.extra.insert("attributes".into(), Value::List(names.into_iter().map(Value::Str).collect()));
        }
        if let Some(base) = kids.iter().find(|c| c.kind() == "base_list") {
            let list = named(*base).into_iter().map(|c| Value::Str(slice(self.src, c).to_owned())).collect();
            r.extra.insert("base".into(), Value::List(list));
        }
        if let Some(t) = n.child_by_field_name("returns").or_else(|| n.child_by_field_name("type")) {
            r.extra.insert("type".into(), Value::Str(slice(self.src, t).to_owned()));
        }
        r
    }

    fn callable(&mut self, kind: &'static str, n: Node<'_>) {
        let mut r = self.decl(kind, n);
        if let Some(p) = n.child_by_field_name("parameters") {
            r.args = named(p)
                .into_iter()
                .filter(|c| c.kind() == "parameter")
                .map(|c| Value::Str(slice(self.src, c).to_owned()))
                .collect();
        }
        self.push(r);
    }

    /// `int a = 1, b;` → one row per declarator; deletable only when alone.
    fn declarators(&mut self, kind: &'static str, holder: Node<'_>) {
        let Some(vd) = named(holder).into_iter().find(|c| c.kind() == "variable_declaration") else { return };
        let decls: Vec<_> = named(vd).into_iter().filter(|c| c.kind() == "variable_declarator").collect();
        let single = decls.len() == 1;
        let base = self.decl(kind, holder);
        let ty = vd.child_by_field_name("type").map(|t| slice(self.src, t).to_owned());
        for d in decls {
            let name = d.child_by_field_name("name");
            let mut r = Row {
                kind,
                start: d.start_byte(),
                end: d.end_byte(),
                name: name.map_or_else(|| "<anonymous>".to_owned(), |c| slice(self.src, c).to_owned()),
                name_span: name.map(span),
                stmt_span: single.then(|| span(holder)),
                extra: base.extra.clone(),
                ..Row::default()
            };
            if let Some(t) = &ty {
                r.extra.insert("type".into(), Value::Str(t.clone()));
            }
            self.push(r);
        }
    }

    fn call(&mut self, n: Node<'_>) {
        let Some(f) = n.child_by_field_name("function") else { return };
        let mut r = Row {
            kind: "call",
            start: n.start_byte(),
            end: n.end_byte(),
            name: slice(self.src, f).to_owned(),
            // `obj.M(x)`: SET name renames only `M`, never the receiver.
            name_span: Some(span(last_name(f))),
            stmt_span: n
                .parent()
                .filter(|p| p.kind() == "expression_statement" && p.named_child_count() == 1)
                .map(span),
            ..Row::default()
        };
        let last = last_name(f);
        if last != f {
            r.extra.insert("method".into(), Value::Str(slice(self.src, last).to_owned()));
        }
        if let Some(a) = n.child_by_field_name("arguments") {
            r.args = named(a).into_iter().map(|c| literal(self.src, c)).collect();
        }
        self.push(r);
    }

    fn using(&mut self, n: Node<'_>) {
        // `using A.B;` has one named child (the target); `using X = A.B;` has
        // two: the alias, then the target.
        let kids = named(n);
        let Some(&target) = kids.last() else { return };
        let alias = (kids.len() >= 2).then(|| kids[0]);
        let text = slice(self.src, n);
        let mut r = Row {
            kind: "import",
            start: n.start_byte(),
            end: n.end_byte(),
            // Same shape as other languages: `name` = the namespace / type
            // brought in, `extra.local` = the alias.
            name: slice(self.src, target).to_owned(),
            name_span: Some(span(target)),
            stmt_span: Some(span(n)),
            ..Row::default()
        };
        r.extra.insert("path".into(), Value::Str(slice(self.src, target).to_owned()));
        if let Some(a) = alias {
            r.extra.insert("local".into(), Value::Str(slice(self.src, a).to_owned()));
        }
        if text.starts_with("global ") {
            r.extra.insert("global".into(), Value::Bool(true));
        }
        if text.contains("using static ") {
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
            "struct_declaration" => {
                let r = out.decl("struct", n);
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
            "record_declaration" | "record_struct_declaration" => {
                let r = out.decl("record", n);
                out.push(r);
            }
            "delegate_declaration" => out.callable("delegate", n),
            "method_declaration" => out.callable("method", n),
            "constructor_declaration" => out.callable("constructor", n),
            "local_function_statement" => out.callable("function", n),
            "lambda_expression" => {
                let mut r = Row {
                    kind: "lambda",
                    start: n.start_byte(),
                    end: n.end_byte(),
                    name: "<anonymous>".into(),
                    ..Row::default()
                };
                if let Some(p) = n.child_by_field_name("parameters") {
                    r.args = vec![Value::Str(slice(source, p).to_owned())];
                }
                out.push(r);
            }
            "destructor_declaration" => out.callable("destructor", n),
            "operator_declaration" | "conversion_operator_declaration" => {
                let mut r = out.decl("operator", n);
                // `operator +`, `implicit operator Money`: no identifier to rename.
                let op = n.child_by_field_name("operator").map(|o| slice(source, o).to_owned());
                r.name = match op {
                    Some(op) => format!("operator {op}"),
                    None => {
                        let head = slice(source, n).split('(').next().unwrap_or("").to_owned();
                        let words: Vec<&str> = head.split_whitespace().collect();
                        let i = words.iter().position(|w| *w == "implicit" || *w == "explicit").unwrap_or(0);
                        words[i..].join(" ")
                    }
                };
                r.name_span = None;
                if let Some(p) = n.child_by_field_name("parameters") {
                    r.args = named(p).into_iter().filter(|c| c.kind() == "parameter").map(|c| Value::Str(slice(source, c).to_owned())).collect();
                }
                out.push(r);
            }
            "indexer_declaration" => {
                let mut r = out.decl("indexer", n);
                r.name = "this".into();
                r.name_span = None;
                if let Some(p) = n.child_by_field_name("parameters") {
                    r.args = named(p).into_iter().filter(|c| c.kind() == "parameter").map(|c| Value::Str(slice(source, c).to_owned())).collect();
                }
                out.push(r);
            }
            "event_field_declaration" => out.declarators("event", n),
            "event_declaration" => {
                let r = out.decl("event", n);
                out.push(r);
            }
            "property_declaration" => {
                let r = out.decl("property", n);
                out.push(r);
            }
            "field_declaration" => out.declarators("field", n),
            "local_declaration_statement" => out.declarators("variable", n),
            "invocation_expression" => out.call(n),
            "namespace_declaration" | "file_scoped_namespace_declaration" => {
                let mut r = out.decl("namespace", n);
                // Dotted names (`A.B`) are not a single identifier; keep them renameable as a whole.
                r.name_span = n.child_by_field_name("name").map(span);
                out.push(r);
            }
            "using_directive" => out.using(n),
            _ => {}
        }
        let mut next = named(n);
        next.reverse();
        stack.extend(next);
    }
    Ok(out.rows)
}
