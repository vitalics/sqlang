//! Go backend using tree-sitter's Go grammar.
//!
//! Kind names follow docs/kinds.md: `func` → function, `func (r T)` → method,
//! func literals → lambda, `type X struct` / `interface` / `= Y` / other
//! definitions → struct / interface / typeAlias / definedType.

use std::collections::BTreeMap;
use std::path::Path;

use sqlang_core::{Category, CodeNode, KindDef, Language, LineIndex, Value, attached_doc_span, starts_doc_comment};
use tree_sitter::Node;

pub struct Go;

const KINDS: &[KindDef] = &[
    KindDef::new("call", Category::Call, "call expression: f(x), pkg.F(x), v.M(x)"),
    KindDef::new("function", Category::Function, "func declaration"),
    KindDef::new("method", Category::Function, "func with a receiver, or an interface method (extra.interface)"),
    KindDef::new("lambda", Category::Function, "func literal"),
    KindDef::new("struct", Category::Type, "type X struct {..}"),
    KindDef::new("interface", Category::Type, "type X interface {..}"),
    KindDef::new("typeAlias", Category::Type, "type X = Y"),
    KindDef::new("definedType", Category::Type, "type X Y (new named type)"),
    KindDef::new("variable", Category::Variable, "var x / x := .."),
    KindDef::new("field", Category::Variable, "struct field; extra.struct, extra.type, extra.tag"),
    KindDef::new("constant", Category::Variable, "const x = .."),
    KindDef::new("package", Category::Module, "package clause"),
    KindDef::new("import", Category::Import, "one import spec; name = alias or last path segment"),
];

fn category(kind: &str) -> Category {
    KINDS.iter().find(|k| k.name == kind).expect("kind declared in KINDS").category
}

impl Language for Go {
    fn id(&self) -> &'static str {
        "go"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["go"]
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
            Some(n) => Err(format!("Go syntax error near line {}", n.start_position().row + 1)),
            None => Ok(()),
        }
    }
    fn names_in_source(&self) -> bool {
        true
    }

    fn starts_with_doc_comment(&self, source: &str) -> bool {
        starts_doc_comment(source, &["//"], &[])
    }

    fn leading_doc_span(&self, source: &str, stmt_start: usize) -> Option<usize> {
        attached_doc_span(source, stmt_start, &["//"], &[])
    }
}

fn parse(source: &str) -> Result<tree_sitter::Tree, String> {
    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&tree_sitter_go::LANGUAGE.into()).map_err(|e| e.to_string())?;
    parser.parse(source, None).ok_or_else(|| "Go parser returned no tree".to_owned())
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

/// Strip one pair of `"` or `` ` `` delimiters (not every quote: struct tags
/// like `json:"name"` end with a quote inside the raw string).
fn unquote(s: &str) -> String {
    for q in ['"', '`'] {
        if let Some(inner) = s.strip_prefix(q).and_then(|r| r.strip_suffix(q)) {
            return inner.to_owned();
        }
    }
    s.to_owned()
}

fn literal(src: &str, n: Node<'_>) -> Value {
    let text = slice(src, n);
    match n.kind() {
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        "nil" => Value::Null,
        "int_literal" | "float_literal" => text.replace('_', "").parse::<f64>().map_or_else(|_| text.into(), Value::Num),
        "interpreted_string_literal" | "raw_string_literal" => Value::Str(unquote(text)),
        "func_literal" => "<fn>".into(),
        _ => text.into(),
    }
}

/// The parent declaration when it holds only this spec (`type X struct{}`,
/// `var x = 1`), so DELETE removes the whole declaration; `None` for one spec
/// inside a `( ... )` group.
fn sole_decl(spec: Node<'_>) -> Option<(usize, usize)> {
    let mut p = spec.parent()?;
    if matches!(p.kind(), "var_spec_list" | "import_spec_list") {
        if p.named_child_count() != 1 {
            return None;
        }
        p = p.parent()?;
    }
    (matches!(p.kind(), "type_declaration" | "var_declaration" | "const_declaration" | "import_declaration")
        && p.named_child_count() == 1)
        .then(|| span(p))
}

struct Out<'s> {
    src: &'s str,
    path: &'s Path,
    lines: LineIndex<'s>,
    include_text: bool,
    test_file: bool,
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
    fn row(&self, kind: &'static str, n: Node<'_>, name_node: Option<Node<'_>>) -> Row {
        Row {
            kind,
            start: n.start_byte(),
            end: n.end_byte(),
            name: name_node.map_or_else(|| "<anonymous>".to_owned(), |c| slice(self.src, c).to_owned()),
            name_span: name_node.map(span),
            ..Row::default()
        }
    }

    fn push(&mut self, r: Row) {
        let (line, column) = self.lines.position(r.start);
        let (end_line, end_column) = self.lines.position(r.end);
        self.rows.push(CodeNode {
            kind: r.kind,
            category: category(r.kind),
            lang: "go",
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

    fn params(&self, n: Node<'_>) -> Vec<Value> {
        n.child_by_field_name("parameters")
            .map(|p| named(p).into_iter().map(|c| Value::Str(slice(self.src, c).to_owned())).collect())
            .unwrap_or_default()
    }

    fn type_params(&self, n: Node<'_>) -> Vec<String> {
        n.child_by_field_name("type_parameters")
            .map(|p| named(p).into_iter().map(|c| slice(self.src, c).to_owned()).collect())
            .unwrap_or_default()
    }

    fn func(&mut self, kind: &'static str, n: Node<'_>) {
        let mut r = self.row(kind, n, n.child_by_field_name("name"));
        r.stmt_span = Some(span(n));
        r.args = self.params(n);
        r.generics = self.type_params(n);
        if let Some(res) = n.child_by_field_name("result") {
            r.extra.insert("returns".into(), Value::Str(slice(self.src, res).to_owned()));
        }
        if let Some(recv) = n.child_by_field_name("receiver") {
            r.extra.insert("receiver".into(), Value::Str(slice(self.src, recv).to_owned()));
        }
        // go test conventions: TestX / BenchmarkX / FuzzX / ExampleX in *_test.go.
        if self.test_file && kind == "function" {
            let name = r.name.as_str();
            if ["Test", "Benchmark", "Fuzz", "Example"].iter().any(|p| name.starts_with(p)) {
                r.extra.insert("test".into(), Value::Bool(true));
            }
        }
        if r.name.starts_with(char::is_uppercase) {
            r.extra.insert("exported".into(), Value::Bool(true));
        }
        self.push(r);
    }

    fn type_spec(&mut self, n: Node<'_>) {
        let ty = n.child_by_field_name("type");
        let kind = match (n.kind(), ty.map(|t| t.kind())) {
            ("type_alias", _) => "typeAlias",
            (_, Some("struct_type")) => "struct",
            (_, Some("interface_type")) => "interface",
            _ => "definedType",
        };
        let mut r = self.row(kind, n, n.child_by_field_name("name"));
        r.stmt_span = sole_decl(n);
        r.generics = self.type_params(n);
        if (kind == "definedType" || kind == "typeAlias")
            && let Some(t) = ty
        {
            r.extra.insert("type".into(), Value::Str(slice(self.src, t).to_owned()));
        }
        if r.name.starts_with(char::is_uppercase) {
            r.extra.insert("exported".into(), Value::Bool(true));
        }
        self.push(r);
    }

    /// `var a, b = 1, 2` / `const x = 1`: one row per name. Only a single name
    /// in a single spec is deletable.
    fn value_spec(&mut self, kind: &'static str, n: Node<'_>) {
        let mut cursor = n.walk();
        let names: Vec<_> = n
            .children_by_field_name("name", &mut cursor)
            .filter(|c| c.kind() == "identifier" && slice(self.src, *c) != "_")
            .collect();
        let single = names.len() == 1;
        for name in names {
            let mut r = self.row(kind, n, Some(name));
            if single {
                r.stmt_span = sole_decl(n);
            }
            if let Some(t) = n.child_by_field_name("type") {
                r.extra.insert("type".into(), Value::Str(slice(self.src, t).to_owned()));
            }
            self.push(r);
        }
    }

    fn short_var(&mut self, n: Node<'_>) {
        let Some(left) = n.child_by_field_name("left") else { return };
        let names: Vec<_> =
            named(left).into_iter().filter(|c| c.kind() == "identifier" && slice(self.src, *c) != "_").collect();
        let single = names.len() == 1;
        for name in names {
            let mut r = self.row("variable", n, Some(name));
            if single {
                r.stmt_span = Some(span(n));
            }
            self.push(r);
        }
    }

    fn call(&mut self, n: Node<'_>) {
        let Some(f) = n.child_by_field_name("function") else { return };
        let mut r = self.row("call", n, Some(f));
        r.stmt_span = n
            .parent()
            .filter(|p| p.kind() == "expression_statement" && p.named_child_count() == 1)
            .map(span);
        // `pkg.F(x)` / `v.M(x)`: SET name renames only `F` / `M`.
        if f.kind() == "selector_expression"
            && let Some(field) = f.child_by_field_name("field")
        {
            r.name_span = Some(span(field));
            r.extra.insert("method".into(), Value::Str(slice(self.src, field).to_owned()));
        }
        if let Some(a) = n.child_by_field_name("arguments") {
            r.args = named(a).into_iter().map(|c| literal(self.src, c)).collect();
        }
        if let Some(ta) = n.child_by_field_name("type_arguments") {
            r.generics = named(ta).into_iter().map(|c| slice(self.src, c).to_owned()).collect();
        }
        self.push(r);
    }

    fn generic_call(&mut self, n: Node<'_>) {
        let Some(ty) = n.child_by_field_name("type").filter(|t| t.kind() == "generic_type") else { return };
        let Some(f) = ty.child_by_field_name("type") else { return };
        let mut r = self.row("call", n, Some(f));
        r.stmt_span = n
            .parent()
            .filter(|p| p.kind() == "expression_statement" && p.named_child_count() == 1)
            .map(span);
        if let Some(ta) = ty.child_by_field_name("type_arguments") {
            r.generics = named(ta).into_iter().map(|c| slice(self.src, c).to_owned()).collect();
        }
        if let Some(op) = n.child_by_field_name("operand") {
            r.args = vec![literal(self.src, op)];
        }
        self.push(r);
    }

    /// Name of the `type X ...` that owns a struct / interface body node.
    fn owner_type(&self, body: Node<'_>) -> Option<String> {
        let mut p = body.parent();
        while let Some(n) = p {
            if matches!(n.kind(), "type_spec" | "type_alias") {
                return n.child_by_field_name("name").map(|c| slice(self.src, c).to_owned());
            }
            p = n.parent();
        }
        None
    }

    /// `A, B int `json:"a"``: one row per name; deletable when alone.
    fn struct_field(&mut self, n: Node<'_>) {
        let mut cursor = n.walk();
        let names: Vec<_> = n.children_by_field_name("name", &mut cursor).collect();
        let owner = self.owner_type(n);
        let single = names.len() == 1;
        for name in names {
            let mut r = self.row("field", n, Some(name));
            if single {
                r.stmt_span = Some(span(n));
            }
            if let Some(t) = n.child_by_field_name("type") {
                r.extra.insert("type".into(), Value::Str(slice(self.src, t).to_owned()));
            }
            if let Some(tag) = n.child_by_field_name("tag") {
                r.extra.insert("tag".into(), Value::Str(unquote(slice(self.src, tag))));
            }
            if let Some(o) = &owner {
                r.extra.insert("struct".into(), Value::Str(o.clone()));
            }
            if r.name.starts_with(char::is_uppercase) {
                r.extra.insert("exported".into(), Value::Bool(true));
            }
            self.push(r);
        }
    }

    fn interface_method(&mut self, n: Node<'_>) {
        let mut r = self.row("method", n, n.child_by_field_name("name"));
        r.stmt_span = Some(span(n));
        r.args = self.params(n);
        if let Some(res) = n.child_by_field_name("result") {
            r.extra.insert("returns".into(), Value::Str(slice(self.src, res).to_owned()));
        }
        if let Some(o) = self.owner_type(n) {
            r.extra.insert("interface".into(), Value::Str(o));
        }
        self.push(r);
    }

    fn import(&mut self, n: Node<'_>) {
        let Some(path) = n.child_by_field_name("path") else { return };
        let full = unquote(slice(self.src, path));
        let alias = n.child_by_field_name("name");
        // Same shape as other languages: `name` = what is imported (last path
        // segment), `extra.local` = the alias. The name lives inside the path
        // string, so it is not renameable through `name`.
        let name = full.rsplit('/').next().unwrap_or(&full).to_owned();
        let mut r = Row {
            kind: "import",
            start: n.start_byte(),
            end: n.end_byte(),
            name,
            name_span: None,
            stmt_span: sole_decl(n),
            ..Row::default()
        };
        if let Some(a) = alias {
            r.extra.insert("local".into(), Value::Str(slice(self.src, a).to_owned()));
        }
        r.extra.insert("path".into(), Value::Str(full));
        self.push(r);
    }
}

fn collect(path: &Path, source: &str, include_text: bool) -> Result<Vec<CodeNode>, String> {
    let tree = parse(source)?;
    let test_file = path.file_name().and_then(|f| f.to_str()).is_some_and(|f| f.ends_with("_test.go"));
    let mut out = Out { src: source, path, lines: LineIndex::new(source), include_text, test_file, rows: Vec::new() };
    let mut stack = vec![tree.root_node()];
    while let Some(n) = stack.pop() {
        match n.kind() {
            "function_declaration" => out.func("function", n),
            "method_declaration" => out.func("method", n),
            "func_literal" => {
                let mut r = out.row("lambda", n, None);
                r.args = out.params(n);
                out.push(r);
            }
            "type_spec" | "type_alias" => out.type_spec(n),
            "var_spec" => out.value_spec("variable", n),
            "const_spec" => out.value_spec("constant", n),
            "short_var_declaration" => out.short_var(n),
            "call_expression" => out.call(n),
            // `G[int](x)` parses as a conversion to a generic type; in practice
            // it is almost always a call of a generic function.
            "type_conversion_expression" => out.generic_call(n),
            "import_spec" => out.import(n),
            // Struct fields only (embedded fields have no name and are skipped).
            "field_declaration" if n.parent().is_some_and(|p| p.kind() == "field_declaration_list") => out.struct_field(n),
            "method_elem" => out.interface_method(n),
            "package_clause" => {
                let name = named(n).into_iter().next();
                let mut r = out.row("package", n, name);
                r.stmt_span = None; // deleting `package` breaks every file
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
