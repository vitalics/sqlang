//! Rust backend using tree-sitter's Rust grammar (error-tolerant, byte offsets).
//!
//! Kind names follow docs/kinds.md: `fn` → function / method, `struct`,
//! `enum`, `union`, `trait`, `type` → typeAlias, `impl` and `mod` → module
//! category, `use` → one `import` (or `export` for `pub use`) row per name.

use std::collections::BTreeMap;
use std::path::Path;

use sqlang_core::{Category, CodeNode, KindDef, Language, LineIndex, Value, attached_doc_span, starts_doc_comment};
use tree_sitter::Node;

pub struct Rust;

const KINDS: &[KindDef] = &[
    KindDef::new("call", Category::Call, "call expression: f(x), a.b(x), T::new()"),
    KindDef::new("macro", Category::Call, "macro invocation: println!(..), vec![..]"),
    KindDef::new("function", Category::Function, "fn item outside impl / trait"),
    KindDef::new("method", Category::Function, "fn inside impl or trait (incl. signatures)"),
    KindDef::new("closure", Category::Function, "closure: |x| .."),
    KindDef::new("macroDef", Category::Function, "macro_rules! definition; args = rule patterns"),
    KindDef::new("struct", Category::Type, "struct"),
    KindDef::new("enum", Category::Type, "enum"),
    KindDef::new("union", Category::Type, "union"),
    KindDef::new("trait", Category::Type, "trait"),
    KindDef::new("typeAlias", Category::Type, "type X = .."),
    KindDef::new("impl", Category::Module, "impl block; name = self type, extra.trait"),
    KindDef::new("module", Category::Module, "mod item"),
    KindDef::new("variable", Category::Variable, "let binding"),
    KindDef::new("constant", Category::Variable, "const item"),
    KindDef::new("static", Category::Variable, "static item"),
    KindDef::new("import", Category::Import, "one name brought in by use"),
    KindDef::new("export", Category::Import, "one name re-exported by pub use"),
];

fn category(kind: &str) -> Category {
    KINDS.iter().find(|k| k.name == kind).expect("kind declared in KINDS").category
}

impl Language for Rust {
    fn id(&self) -> &'static str {
        "rust"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["rs"]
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
        let root = tree.root_node();
        if root.has_error() {
            let at = first_error(root).map_or(0, |n| n.start_position().row + 1);
            return Err(format!("Rust syntax error near line {at}"));
        }
        Ok(())
    }
    fn starts_with_doc_comment(&self, source: &str) -> bool {
        starts_doc_comment(source, &["///", "//!"], &["/**", "/*!"])
    }

    fn leading_doc_span(&self, source: &str, stmt_start: usize) -> Option<usize> {
        attached_doc_span(source, stmt_start, &["///", "//!"], &[("/**", "*/"), ("/*!", "*/")])
    }

    /// Names are identifiers / paths sliced from the source.
    fn names_in_source(&self) -> bool {
        true
    }
}

fn parse(source: &str) -> Result<tree_sitter::Tree, String> {
    let mut parser = tree_sitter::Parser::new();
    parser.set_language(&tree_sitter_rust::LANGUAGE.into()).map_err(|e| e.to_string())?;
    parser.parse(source, None).ok_or_else(|| "Rust parser returned no tree".to_owned())
}

fn first_error(node: Node<'_>) -> Option<Node<'_>> {
    if node.is_error() || node.is_missing() {
        return Some(node);
    }
    let mut cursor = node.walk();
    let children: Vec<_> = node.children(&mut cursor).collect();
    children.into_iter().filter(|c| c.has_error()).find_map(first_error)
}

fn slice<'a>(src: &'a str, n: Node<'_>) -> &'a str {
    &src[n.start_byte()..n.end_byte()]
}

fn named_children(node: Node<'_>) -> Vec<Node<'_>> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).collect()
}

fn span(n: Node<'_>) -> (usize, usize) {
    (n.start_byte(), n.end_byte())
}

/// `#[...]` items directly before `node` (outer attributes), in order.
fn attributes(node: Node<'_>) -> Vec<Node<'_>> {
    let mut out = Vec::new();
    let mut prev = node.prev_named_sibling();
    while let Some(p) = prev {
        if p.kind() != "attribute_item" {
            break;
        }
        out.push(p);
        prev = p.prev_named_sibling();
    }
    out.reverse();
    out
}

fn in_impl_or_trait(node: Node<'_>) -> bool {
    node.parent()
        .filter(|p| p.kind() == "declaration_list")
        .and_then(|p| p.parent())
        .is_some_and(|g| matches!(g.kind(), "impl_item" | "trait_item"))
}

fn literal(src: &str, n: Node<'_>) -> Value {
    let text = slice(src, n);
    match n.kind() {
        "boolean_literal" => Value::Bool(text == "true"),
        "integer_literal" | "float_literal" => {
            let digits: String = text.chars().take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '_').collect();
            digits.replace('_', "").parse::<f64>().map_or_else(|_| text.into(), Value::Num)
        }
        "string_literal" => match n.child_by_field_name("content").or_else(|| named_children(n).into_iter().find(|c| c.kind() == "string_content")) {
            Some(c) if named_children(n).len() == 1 => Value::Str(slice(src, c).to_owned()),
            None if text == "\"\"" => Value::Str(String::new()),
            _ => text.into(),
        },
        "closure_expression" => "<fn>".into(),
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

impl Row {
    fn new(kind: &'static str, n: Node<'_>, name: String) -> Row {
        Row {
            kind,
            start: n.start_byte(),
            end: n.end_byte(),
            name,
            name_span: None,
            stmt_span: None,
            args: Vec::new(),
            generics: Vec::new(),
            extra: BTreeMap::new(),
        }
    }
}

impl Out<'_> {
    fn push(&mut self, r: Row) {
        let (line, column) = self.lines.position(r.start);
        let (end_line, end_column) = self.lines.position(r.end);
        self.rows.push(CodeNode {
            kind: r.kind,
            category: category(r.kind),
            lang: "rust",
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

    /// An item row: name field, generics, attributes, visibility; the
    /// deletable statement includes the item's attributes.
    fn item(&mut self, kind: &'static str, n: Node<'_>) -> Row {
        let name_node = n.child_by_field_name("name");
        let name = name_node.map_or_else(|| "<anonymous>".to_owned(), |c| slice(self.src, c).to_owned());
        let mut row = Row::new(kind, n, name);
        row.name_span = name_node.map(span);
        if let Some(tp) = n.child_by_field_name("type_parameters") {
            row.generics = named_children(tp).into_iter().map(|c| slice(self.src, c).to_owned()).collect();
        }
        let attrs = attributes(n);
        let start = attrs.first().map_or(n.start_byte(), |a| a.start_byte());
        row.stmt_span = Some((start, n.end_byte()));
        if !attrs.is_empty() {
            let list: Vec<Value> = attrs.iter().map(|a| Value::Str(slice(self.src, *a).to_owned())).collect();
            let is_test = attrs.iter().any(|a| {
                let t = slice(self.src, *a);
                t.contains("test") && !t.contains("cfg(test)")
            });
            row.extra.insert("attributes".into(), Value::List(list));
            if is_test {
                row.extra.insert("test".into(), Value::Bool(true));
            }
        }
        if let Some(vis) = named_children(n).into_iter().find(|c| c.kind() == "visibility_modifier") {
            row.extra.insert("visibility".into(), Value::Str(slice(self.src, vis).to_owned()));
        }
        row
    }

    /// Expression statement holding exactly this expression (`f();`), if any.
    fn expr_stmt(n: Node<'_>) -> Option<(usize, usize)> {
        n.parent().filter(|p| p.kind() == "expression_statement" && p.named_child_count() == 1).map(span)
    }

    fn function(&mut self, n: Node<'_>) {
        let kind = if in_impl_or_trait(n) { "method" } else { "function" };
        let mut row = self.item(kind, n);
        if let Some(params) = n.child_by_field_name("parameters") {
            row.args = named_children(params)
                .into_iter()
                .filter(|p| p.kind() != "attribute_item")
                .map(|p| Value::Str(slice(self.src, p).to_owned()))
                .collect();
        }
        if let Some(m) = named_children(n).into_iter().find(|c| c.kind() == "function_modifiers") {
            let m = slice(self.src, m);
            for flag in ["async", "unsafe", "const", "extern"] {
                if m.split_whitespace().any(|w| w == flag) {
                    row.extra.insert(flag.into(), Value::Bool(true));
                }
            }
        }
        if let Some(ret) = n.child_by_field_name("return_type") {
            row.extra.insert("returns".into(), Value::Str(slice(self.src, ret).to_owned()));
        }
        self.push(row);
    }

    fn impl_block(&mut self, n: Node<'_>) {
        let ty = n.child_by_field_name("type");
        let mut row = self.item("impl", n);
        row.name = ty.map_or_else(|| "<anonymous>".to_owned(), |t| slice(self.src, t).to_owned());
        row.name_span = None; // renaming a type is a type rename, not an impl rename
        if let Some(t) = n.child_by_field_name("trait") {
            row.extra.insert("trait".into(), Value::Str(slice(self.src, t).to_owned()));
        }
        self.push(row);
    }

    fn call(&mut self, n: Node<'_>) {
        let Some(callee) = n.child_by_field_name("function") else { return };
        let mut row = Row::new("call", n, slice(self.src, callee).to_owned());
        row.stmt_span = Self::expr_stmt(n);
        // `self.cache.get(k)` → method "get". SET name renames only that last
        // segment, so the receiver / path is never dropped.
        let last = match callee.kind() {
            "field_expression" => callee.child_by_field_name("field"),
            "scoped_identifier" => callee.child_by_field_name("name"),
            "generic_function" => callee.child_by_field_name("function").map(last_segment),
            _ => None,
        };
        row.name_span = Some(span(last.unwrap_or(callee)));
        if let Some(l) = last {
            row.extra.insert("method".into(), Value::Str(slice(self.src, l).to_owned()));
        }
        if let Some(a) = n.child_by_field_name("arguments") {
            row.args = named_children(a).into_iter().map(|c| literal(self.src, c)).collect();
        }
        self.push(row);
    }

    fn macro_call(&mut self, n: Node<'_>) {
        let Some(m) = n.child_by_field_name("macro") else { return };
        let mut row = Row::new("macro", n, slice(self.src, m).to_owned());
        row.name_span = Some(span(m));
        row.stmt_span = Self::expr_stmt(n);
        // First string literal in the token tree: `panic!("msg")`, `println!("{x}")`.
        if let Some(tt) = named_children(n).into_iter().find(|c| c.kind() == "token_tree")
            && let Some(s) = named_children(tt).into_iter().find(|c| c.kind() == "string_literal")
        {
            row.args = vec![literal(self.src, s)];
        }
        self.push(row);
        if let Some(tt) = named_children(n).into_iter().find(|c| c.kind() == "token_tree") {
            self.calls_in_tokens(tt);
        }
    }

    /// Macro arguments are an unparsed token tree, so `assert_eq!(f(1), 2)`
    /// hides the call `f(1)`. Recover `ident(...)` and `ident!(...)` patterns
    /// as rows marked `extra.inMacro`, so search and rename still see them.
    fn calls_in_tokens(&mut self, tt: Node<'_>) {
        let kids = named_children(tt);
        for (i, k) in kids.iter().enumerate() {
            if k.kind() == "token_tree" {
                self.calls_in_tokens(*k);
                continue;
            }
            if k.kind() != "identifier" {
                continue;
            }
            let Some(next) = kids.get(i + 1) else { continue };
            // `ident (` with nothing between: a call (not `ident ! (`, which
            // tree-sitter keeps as separate tokens we do not reinterpret).
            if next.kind() == "token_tree"
                && slice(self.src, *next).starts_with('(')
                && k.end_byte() == next.start_byte()
            {
                let mut row = Row::new("call", *k, slice(self.src, *k).to_owned());
                row.end = next.end_byte();
                row.name_span = Some(span(*k));
                row.extra.insert("inMacro".into(), Value::Bool(true));
                self.push(row);
            }
        }
    }

    fn binding(&mut self, kind: &'static str, n: Node<'_>, name_field: &str) {
        let name_node = n.child_by_field_name(name_field);
        let mut row = if kind == "variable" {
            let mut r = Row::new(kind, n, name_node.map_or_else(|| "<anonymous>".to_owned(), |c| slice(self.src, c).to_owned()));
            r.name_span = name_node.filter(|c| c.kind() == "identifier").map(span);
            r.stmt_span = Some(span(n));
            r
        } else {
            self.item(kind, n)
        };
        if let Some(t) = n.child_by_field_name("type") {
            row.extra.insert("type".into(), Value::Str(slice(self.src, t).to_owned()));
        }
        self.push(row);
    }

    /// `use a::{b, c as d, e::*};` → rows b, d (local, path a::c), * ...
    fn use_decl(&mut self, n: Node<'_>) {
        let Some(arg) = n.child_by_field_name("argument") else { return };
        let public = named_children(n).iter().any(|c| c.kind() == "visibility_modifier");
        let mut leaves = Vec::new();
        collect_use(self.src, arg, String::new(), &mut leaves);
        let single = leaves.len() == 1;
        let attrs = attributes(n);
        let stmt_start = attrs.first().map_or(n.start_byte(), |a| a.start_byte());
        for leaf in leaves {
            let mut row = Row::new(if public { "export" } else { "import" }, leaf.node, leaf.name);
            row.name_span = leaf.name_span;
            if single {
                row.stmt_span = Some((stmt_start, n.end_byte()));
            }
            row.extra.insert("path".into(), Value::Str(leaf.path));
            if let Some(local) = leaf.local {
                row.extra.insert("local".into(), Value::Str(local));
            }
            self.push(row);
        }
    }
}

struct UseLeaf<'t> {
    node: Node<'t>,
    name: String,
    name_span: Option<(usize, usize)>,
    path: String,
    local: Option<String>,
}

fn join_path(prefix: &str, rest: &str) -> String {
    if prefix.is_empty() { rest.to_owned() } else { format!("{prefix}::{rest}") }
}

fn collect_use<'t>(src: &str, n: Node<'t>, prefix: String, out: &mut Vec<UseLeaf<'t>>) {
    match n.kind() {
        "use_list" => {
            for c in named_children(n) {
                collect_use(src, c, prefix.clone(), out);
            }
        }
        "scoped_use_list" => {
            let base = n.child_by_field_name("path").map_or(String::new(), |p| slice(src, p).to_owned());
            if let Some(list) = n.child_by_field_name("list") {
                collect_use(src, list, join_path(&prefix, &base), out);
            }
        }
        "use_as_clause" => {
            let (Some(p), Some(alias)) = (n.child_by_field_name("path"), n.child_by_field_name("alias")) else { return };
            let last = last_segment(p);
            out.push(UseLeaf {
                node: n,
                name: slice(src, last).to_owned(),
                name_span: Some(span(last)),
                path: join_path(&prefix, slice(src, p)),
                local: Some(slice(src, alias).to_owned()),
            });
        }
        "use_wildcard" => out.push(UseLeaf {
            node: n,
            name: "*".into(),
            name_span: None,
            path: join_path(&prefix, slice(src, n)),
            local: None,
        }),
        // identifier, scoped_identifier, self, crate, super, ...
        _ => {
            let last = last_segment(n);
            out.push(UseLeaf {
                node: n,
                name: slice(src, last).to_owned(),
                name_span: matches!(last.kind(), "identifier" | "type_identifier").then(|| span(last)),
                path: join_path(&prefix, slice(src, n)),
                local: None,
            });
        }
    }
}

fn last_segment(n: Node<'_>) -> Node<'_> {
    if n.kind() == "scoped_identifier"
        && let Some(name) = n.child_by_field_name("name")
    {
        return name;
    }
    n
}

fn collect(path: &Path, source: &str, include_text: bool) -> Result<Vec<CodeNode>, String> {
    let tree = parse(source)?;
    let mut out = Out { src: source, path, lines: LineIndex::new(source), include_text, rows: Vec::new() };
    // Error-tolerant: rows come from the parts that parsed. Write statements
    // still refuse to touch a file whose syntax breaks (see `check`).
    let mut stack = vec![tree.root_node()];
    while let Some(n) = stack.pop() {
        match n.kind() {
            "function_item" | "function_signature_item" => out.function(n),
            "struct_item" => {
                let r = out.item("struct", n);
                out.push(r);
            }
            "enum_item" => {
                let r = out.item("enum", n);
                out.push(r);
            }
            "union_item" => {
                let r = out.item("union", n);
                out.push(r);
            }
            "trait_item" => {
                let r = out.item("trait", n);
                out.push(r);
            }
            "type_item" => {
                let r = out.item("typeAlias", n);
                out.push(r);
            }
            "mod_item" => {
                let r = out.item("module", n);
                out.push(r);
            }
            "impl_item" => out.impl_block(n),
            "macro_definition" => {
                let mut r = out.item("macroDef", n);
                r.args = named_children(n)
                    .into_iter()
                    .filter(|c| c.kind() == "macro_rule")
                    .filter_map(|c| c.child_by_field_name("left"))
                    .map(|l| Value::Str(slice(source, l).to_owned()))
                    .collect();
                out.push(r);
            }
            "const_item" => out.binding("constant", n, "name"),
            "static_item" => out.binding("static", n, "name"),
            "let_declaration" => out.binding("variable", n, "pattern"),
            "call_expression" => out.call(n),
            "macro_invocation" => out.macro_call(n),
            "closure_expression" => {
                let mut row = Row::new("closure", n, "<anonymous>".into());
                if let Some(p) = n.child_by_field_name("parameters") {
                    row.args = named_children(p).into_iter().map(|c| Value::Str(slice(source, c).to_owned())).collect();
                }
                out.push(row);
            }
            "use_declaration" => out.use_decl(n),
            _ => {}
        }
        let mut next = named_children(n);
        next.reverse();
        stack.extend(next);
    }
    Ok(out.rows)
}
