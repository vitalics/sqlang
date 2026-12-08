//! C++ backend using tree-sitter's C++ grammar.

use std::collections::BTreeMap;
use std::path::Path;

use sqlang_core::{Category, CodeNode, KindDef, Language, LineIndex, Value};
use tree_sitter::Node;

pub struct Cpp;

const KINDS: &[KindDef] = &[
    KindDef::new("call", Category::Call, "function or method call"),
    KindDef::new("new", Category::Call, "object creation: new T(x)"),
    KindDef::new("function", Category::Function, "free function definition"),
    KindDef::new("method", Category::Function, "class member function"),
    KindDef::new("constructor", Category::Function, "constructor"),
    KindDef::new("destructor", Category::Function, "destructor"),
    KindDef::new("operator", Category::Function, "overloaded operator"),
    KindDef::new("lambda", Category::Function, "lambda expression"),
    KindDef::new(
        "macroDef",
        Category::Function,
        "object-like or function-like #define",
    ),
    KindDef::new("class", Category::Type, "class specifier"),
    KindDef::new("struct", Category::Type, "struct specifier"),
    KindDef::new("union", Category::Type, "union specifier"),
    KindDef::new("enum", Category::Type, "enum specifier"),
    KindDef::new("typeAlias", Category::Type, "typedef or using alias"),
    KindDef::new("namespace", Category::Module, "namespace definition"),
    KindDef::new("field", Category::Variable, "class, struct or union field"),
    KindDef::new("variable", Category::Variable, "global or local variable"),
    KindDef::new(
        "import",
        Category::Import,
        "#include; name and extra.path = header",
    ),
];

fn category(kind: &str) -> Category {
    KINDS
        .iter()
        .find(|k| k.name == kind)
        .expect("kind declared in KINDS")
        .category
}

impl Language for Cpp {
    fn id(&self) -> &'static str {
        "cpp"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["cpp", "cc", "cxx", "c++", "hpp", "hh", "hxx", "h++"]
    }
    fn matches_path(&self, path: &Path) -> bool {
        let in_cpp_tree = path.components().any(|c| c.as_os_str() == "c++");
        (in_cpp_tree && (path.extension().is_none() || path.extension().is_some_and(|e| e == "h")))
            || path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| self.extensions().contains(&e))
    }
    fn version(&self) -> &'static str {
        concat!(env!("CARGO_PKG_VERSION"), "+2")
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
            Some(n) => Err(format!(
                "C++ syntax error near line {}",
                n.start_position().row + 1
            )),
            None => Ok(()),
        }
    }
    fn names_in_source(&self) -> bool {
        true
    }
}

fn parse(source: &str) -> Result<tree_sitter::Tree, String> {
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&tree_sitter_cpp::LANGUAGE.into())
        .map_err(|e| e.to_string())?;
    parser
        .parse(source, None)
        .ok_or_else(|| "C++ parser returned no tree".to_owned())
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

fn literal(src: &str, n: Node<'_>) -> Value {
    let text = slice(src, n);
    match n.kind() {
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        "null" | "nullptr" => Value::Null,
        "number_literal" => text
            .trim_end_matches(|c: char| c.is_ascii_alphabetic())
            .replace('\'', "")
            .parse::<f64>()
            .map_or_else(|_| text.into(), Value::Num),
        "string_literal" | "char_literal" => Value::Str(text.trim_matches(['"', '\'']).to_owned()),
        "lambda_expression" => "<fn>".into(),
        _ => text.into(),
    }
}

fn function_declarator(n: Node<'_>) -> Option<Node<'_>> {
    if n.child_by_field_name("declarator")
        .is_some_and(|d| d.kind() == "parenthesized_declarator")
    {
        return None;
    }
    if n.kind() == "function_declarator" {
        return Some(n);
    }
    if n.kind() == "parenthesized_declarator" {
        return None;
    }
    n.child_by_field_name("declarator")
        .and_then(function_declarator)
}

fn declarator_name(n: Node<'_>) -> Option<Node<'_>> {
    if matches!(
        n.kind(),
        "identifier" | "type_identifier" | "field_identifier" | "destructor_name" | "operator_name"
    ) {
        return Some(n);
    }
    if n.kind() == "qualified_identifier" {
        return n.child_by_field_name("name").and_then(declarator_name);
    }
    if matches!(n.kind(), "function_declarator" | "parameter_list") {
        return n
            .child_by_field_name("declarator")
            .and_then(declarator_name);
    }
    n.child_by_field_name("declarator")
        .and_then(declarator_name)
        .or_else(|| named(n).into_iter().find_map(declarator_name))
}

fn template_owner(n: Node<'_>) -> Option<Node<'_>> {
    n.parent().filter(|p| p.kind() == "template_declaration")
}

fn class_owner(mut n: Node<'_>) -> Option<Node<'_>> {
    while let Some(p) = n.parent() {
        if matches!(p.kind(), "class_specifier" | "struct_specifier") {
            return Some(p);
        }
        n = p;
    }
    None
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
    fn row(&self, kind: &'static str, n: Node<'_>, name: Option<Node<'_>>) -> Row {
        let owner = template_owner(n).unwrap_or(n);
        Row {
            kind,
            start: owner.start_byte(),
            end: n.end_byte(),
            name: name.map_or_else(
                || "<anonymous>".to_owned(),
                |c| slice(self.src, c).to_owned(),
            ),
            name_span: name.map(span),
            stmt_span: Some(span(owner)),
            ..Row::default()
        }
    }

    fn push(&mut self, r: Row) {
        let (line, column) = self.lines.position(r.start);
        let (end_line, end_column) = self.lines.position(r.end);
        self.rows.push(CodeNode {
            kind: r.kind,
            category: category(r.kind),
            lang: "cpp",
            name: r.name,
            args: r.args,
            generics: r.generics,
            text: if self.include_text {
                self.src[r.start..r.end].to_owned()
            } else {
                String::new()
            },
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

    fn generics(&self, n: Node<'_>) -> Vec<String> {
        template_owner(n)
            .and_then(|t| t.child_by_field_name("parameters"))
            .map(|p| {
                named(p)
                    .into_iter()
                    .map(|c| slice(self.src, c).to_owned())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn type_decl(&mut self, kind: &'static str, n: Node<'_>) {
        let mut r = self.row(kind, n, n.child_by_field_name("name"));
        r.generics = self.generics(n);
        if let Some(base) = n.child_by_field_name("bases").or_else(|| {
            named(n)
                .into_iter()
                .find(|c| c.kind() == "base_class_clause")
        }) {
            r.extra.insert(
                "base".into(),
                Value::List(
                    named(base)
                        .into_iter()
                        .map(|b| Value::Str(slice(self.src, b).to_owned()))
                        .collect(),
                ),
            );
        }
        self.push(r);
    }

    fn function(&mut self, n: Node<'_>) {
        let Some(decl) = n.child_by_field_name("declarator") else {
            return;
        };
        let Some(name) = declarator_name(decl) else {
            return;
        };
        let owner = class_owner(n);
        let kind = if name.kind() == "destructor_name" {
            "destructor"
        } else if name.kind() == "operator_name" {
            "operator"
        } else if owner.is_some_and(|c| {
            c.child_by_field_name("name")
                .is_some_and(|cn| slice(self.src, cn) == slice(self.src, name))
        }) {
            "constructor"
        } else if owner.is_some() {
            "method"
        } else {
            "function"
        };
        let mut r = self.row(kind, n, Some(name));
        r.generics = self.generics(n);
        if let Some(t) = n.child_by_field_name("type") {
            r.extra
                .insert("returns".into(), Value::Str(slice(self.src, t).to_owned()));
        }
        if let Some(c) = owner.and_then(|c| c.child_by_field_name("name")) {
            r.extra
                .insert("class".into(), Value::Str(slice(self.src, c).to_owned()));
        }
        if let Some(params) =
            function_declarator(decl).and_then(|d| d.child_by_field_name("parameters"))
        {
            r.args = named(params)
                .into_iter()
                .map(|p| Value::Str(slice(self.src, p).to_owned()))
                .collect();
        }
        self.push(r);
    }

    fn declaration(&mut self, kind: &'static str, n: Node<'_>) {
        let mut cursor = n.walk();
        let decls: Vec<_> = n
            .children_by_field_name("declarator", &mut cursor)
            .collect();
        let single = decls.len() == 1;
        for d in decls {
            if let Some(fd) = function_declarator(d) {
                let Some(name) = declarator_name(d) else {
                    continue;
                };
                let owner = class_owner(n);
                let callable_kind = if name.kind() == "destructor_name" {
                    "destructor"
                } else if name.kind() == "operator_name" {
                    "operator"
                } else if owner.is_some_and(|c| {
                    c.child_by_field_name("name")
                        .is_some_and(|cn| slice(self.src, cn) == slice(self.src, name))
                }) {
                    "constructor"
                } else if owner.is_some() {
                    "method"
                } else {
                    "function"
                };
                let mut r = self.row(callable_kind, n, Some(name));
                r.generics = self.generics(n);
                r.stmt_span = single.then(|| span(template_owner(n).unwrap_or(n)));
                r.args = fd
                    .child_by_field_name("parameters")
                    .map(|p| {
                        named(p)
                            .into_iter()
                            .map(|c| Value::Str(slice(self.src, c).to_owned()))
                            .collect()
                    })
                    .unwrap_or_default();
                if let Some(t) = n.child_by_field_name("type") {
                    r.extra
                        .insert("returns".into(), Value::Str(slice(self.src, t).to_owned()));
                }
                if let Some(c) = owner.and_then(|c| c.child_by_field_name("name")) {
                    r.extra
                        .insert("class".into(), Value::Str(slice(self.src, c).to_owned()));
                }
                self.push(r);
                continue;
            }
            let Some(name) = declarator_name(d) else {
                continue;
            };
            let mut r = self.row(kind, d, Some(name));
            r.stmt_span = single.then(|| span(n));
            if let Some(t) = n.child_by_field_name("type") {
                r.extra
                    .insert("type".into(), Value::Str(slice(self.src, t).to_owned()));
            }
            self.push(r);
        }
    }

    fn call(&mut self, n: Node<'_>) {
        let Some(function) = n.child_by_field_name("function") else {
            return;
        };
        let name = match function.kind() {
            "field_expression" => function.child_by_field_name("field"),
            "qualified_identifier" | "template_function" => function
                .child_by_field_name("name")
                .and_then(declarator_name),
            "identifier" => Some(function),
            _ => declarator_name(function),
        };
        let Some(name) = name else { return };
        let mut r = self.row("call", n, Some(name));
        r.name = slice(self.src, function).to_owned();
        r.stmt_span = n
            .parent()
            .filter(|p| p.kind() == "expression_statement")
            .map(span);
        r.extra.insert(
            "method".into(),
            Value::Str(slice(self.src, name).to_owned()),
        );
        if let Some(args) = n.child_by_field_name("arguments") {
            r.args = named(args)
                .into_iter()
                .map(|a| literal(self.src, a))
                .collect();
        }
        if function.kind() == "template_function"
            && let Some(args) = function.child_by_field_name("arguments")
        {
            r.generics = named(args)
                .into_iter()
                .map(|a| slice(self.src, a).to_owned())
                .collect();
        }
        self.push(r);
    }

    fn new_object(&mut self, n: Node<'_>) {
        let Some(ty) = n.child_by_field_name("type") else {
            return;
        };
        let mut r = self.row("new", n, None);
        r.name = slice(self.src, ty).to_owned();
        r.stmt_span = n
            .parent()
            .filter(|p| p.kind() == "expression_statement")
            .map(span);
        if let Some(args) = n.child_by_field_name("arguments") {
            r.args = named(args)
                .into_iter()
                .map(|a| literal(self.src, a))
                .collect();
        }
        self.push(r);
    }

    fn import(&mut self, n: Node<'_>) {
        let Some(path) = n.child_by_field_name("path") else {
            return;
        };
        let raw = slice(self.src, path);
        let header = raw
            .trim_start_matches(['<', '"'])
            .trim_end_matches(['>', '"']);
        let offset = raw.find(header).unwrap_or(0);
        let mut r = self.row("import", n, None);
        r.name = header.to_owned();
        r.name_span = Some((
            path.start_byte() + offset,
            path.start_byte() + offset + header.len(),
        ));
        r.extra.insert("path".into(), Value::Str(header.to_owned()));
        if raw.starts_with('<') {
            r.extra.insert("system".into(), Value::Bool(true));
        }
        self.push(r);
    }
}

fn collect(path: &Path, source: &str, include_text: bool) -> Result<Vec<CodeNode>, String> {
    let tree = parse(source)?;
    let mut out = Out {
        src: source,
        path,
        lines: LineIndex::new(source),
        include_text,
        rows: Vec::new(),
    };
    let mut stack = vec![tree.root_node()];
    while let Some(n) = stack.pop() {
        match n.kind() {
            "function_definition" => out.function(n),
            "class_specifier" => out.type_decl("class", n),
            "struct_specifier" => out.type_decl("struct", n),
            "union_specifier" => out.type_decl("union", n),
            "enum_specifier" => out.type_decl("enum", n),
            "namespace_definition" => {
                out.push(out.row("namespace", n, n.child_by_field_name("name")))
            }
            "type_definition" | "alias_declaration" => {
                if let Some(d) = n
                    .child_by_field_name("declarator")
                    .or_else(|| n.child_by_field_name("name"))
                    .and_then(declarator_name)
                {
                    out.push(out.row("typeAlias", n, Some(d)));
                }
            }
            "declaration" => out.declaration("variable", n),
            "field_declaration" => out.declaration("field", n),
            "call_expression" => out.call(n),
            "new_expression" => out.new_object(n),
            "lambda_expression" => {
                let mut r = out.row("lambda", n, None);
                r.stmt_span = None;
                if let Some(params) = n.child_by_field_name("parameters") {
                    r.args = named(params)
                        .into_iter()
                        .map(|p| Value::Str(slice(source, p).to_owned()))
                        .collect();
                }
                out.push(r);
            }
            "preproc_include" => out.import(n),
            "preproc_def" | "preproc_function_def" => {
                let mut r = out.row("macroDef", n, n.child_by_field_name("name"));
                if let Some(params) = n.child_by_field_name("parameters") {
                    r.args = named(params)
                        .into_iter()
                        .map(|p| Value::Str(slice(source, p).to_owned()))
                        .collect();
                }
                out.push(r);
            }
            _ => {}
        }
        let mut next = named(n);
        next.reverse();
        stack.extend(next);
    }
    Ok(out.rows)
}
