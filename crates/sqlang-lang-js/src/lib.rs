//! JavaScript / TypeScript backend for SQL-lang, built on the oxc parser.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    AccessorProperty, Argument, ArrowFunctionExpression, CallExpression, Class, ExportDefaultDeclaration,
    ExportDeclaration, ExportDefaultDeclarationKind, ExportFromDeclaration, ExportNamedDeclaration,
    ExportSpecifier, Expression, ImportDeclaration, ImportDeclarationSpecifier, ModuleExportName, ExpressionStatement, Function,
    VariableDeclaration,
    MethodDefinition, PropertyDefinition, PropertyKey, TSAccessibility, TSEnumDeclaration, TSExternalModuleDeclaration, TSInterfaceDeclaration, TSNamespaceDeclaration,
    TSTypeAliasDeclaration, TSTypeParameterDeclaration, VariableDeclarator,
};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_span::{GetSpan, SourceType, Span};
use oxc_syntax::scope::ScopeFlags;
use sqlang_core::{Category, CodeNode, KindDef, Language, LineIndex, Value, attached_doc_span, starts_doc_comment};

/// Value of a function / class argument in `args`.
pub const FN_PLACEHOLDER: &str = "<fn>";
pub const CLASS_PLACEHOLDER: &str = "<class>";

const KINDS: &[KindDef] = &[
    KindDef::new("call", Category::Call, "call expression: f(), a.b()"),
    KindDef::new("function", Category::Function, "function declaration or expression"),
    KindDef::new("arrow", Category::Function, "arrow function"),
    KindDef::new("method", Category::Function, "class / object method, getter, setter, constructor"),
    KindDef::new("class", Category::Type, "class declaration or expression"),
    KindDef::new("interface", Category::Type, "TS interface"),
    KindDef::new("enum", Category::Type, "TS enum"),
    KindDef::new("typeAlias", Category::Type, "TS type alias: type X = ..."),
    KindDef::new("variable", Category::Variable, "variable declarator"),
    KindDef::new("field", Category::Variable, "class property definition"),
    KindDef::new("namespace", Category::Module, "TS namespace: namespace X {}"),
    KindDef::new("module", Category::Module, "TS ambient module: declare module 'x' {}"),
    KindDef::new("import", Category::Import, "one imported binding: import { a as b } from 'x'"),
    KindDef::new("export", Category::Import, "one export specifier: export { a as b } [from 'x']"),
];

fn category(kind: &str) -> Category {
    KINDS.iter().find(|k| k.name == kind).expect("kind declared in KINDS").category
}

pub struct JavaScript;

impl Language for JavaScript {
    fn id(&self) -> &'static str {
        "js"
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["js", "mjs", "cjs", "jsx", "ts", "mts", "cts", "tsx"]
    }

    fn version(&self) -> &'static str {
        // Bump the suffix when rows change without a crate version bump.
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

    /// Names are identifiers / callee text sliced from the source. One known
    /// exception: a string-literal import/export name written with escapes
    /// (`export { a as "\u0062" }`) is unescaped, so a `name = 'b'` query can
    /// miss that file. Accepted: such names are vanishingly rare.
    fn names_in_source(&self) -> bool {
        true
    }

    fn starts_with_doc_comment(&self, source: &str) -> bool {
        starts_doc_comment(source, &["///"], &["/**"])
    }

    fn leading_doc_span(&self, source: &str, stmt_start: usize) -> Option<usize> {
        attached_doc_span(source, stmt_start, &["///"], &[("/**", "*/")])
    }

    /// oxc recovers from most syntax errors; any diagnostic counts here.
    /// Some early errors (`break` outside a loop, duplicate `let`) are only
    /// found by semantic analysis, so that runs too.
    fn check(&self, path: &Path, source: &str) -> Result<(), String> {
        let source_type = SourceType::from_path(path).map_err(|e| e.to_string())?;
        let allocator = Allocator::default();
        let ret = Parser::new(&allocator, source, source_type).parse();
        if let Some(d) = ret.diagnostics.iter().next() {
            return Err(d.to_string());
        }
        let sem = oxc_semantic::SemanticBuilder::new().with_check_syntax_error(true).build(&ret.program);
        match sem.diagnostics.iter().next() {
            Some(d) => Err(d.to_string()),
            None => Ok(()),
        }
    }
}

fn collect(path: &Path, source: &str, include_text: bool) -> Result<Vec<CodeNode>, String> {
        let source_type = SourceType::from_path(path).map_err(|e| e.to_string())?;
        let allocator = Allocator::default();
        let ret = Parser::new(&allocator, source, source_type).parse();
        if ret.fatal_error {
            let msg = ret.diagnostics.iter().next().map(|e| e.to_string()).unwrap_or_default();
            return Err(format!("parse failed: {msg}"));
        }

        let mut v = Collector {
            src: source,
            path,
            lines: LineIndex::new(source),
            names: HashMap::new(),
            name_spans: HashMap::new(),
            methods: HashSet::new(),
            outer: HashMap::new(),
            include_text,
            out: Vec::new(),
        };
        v.visit_program(&ret.program);
        Ok(v.out)
}

/// Row under construction; `Collector::push` fills positions and text.
struct Row {
    kind: &'static str,
    span: Span,
    name: String,
    name_span: Option<Span>,
    /// The node is a statement by itself (declarations, not expressions).
    stmt_self: bool,
    args: Vec<Value>,
    generics: Vec<String>,
    extra: BTreeMap<String, Value>,
}

impl Row {
    fn new(kind: &'static str, span: Span, name: String) -> Self {
        Row { kind, span, name, name_span: None, stmt_self: false, args: Vec::new(), generics: Vec::new(), extra: BTreeMap::new() }
    }

    fn named(mut self, span: Option<Span>) -> Self {
        self.name_span = span;
        self
    }

    fn statement(mut self, yes: bool) -> Self {
        self.stmt_self = yes;
        self
    }
}

fn pair(s: Span) -> (usize, usize) {
    (s.start as usize, s.end as usize)
}

struct Collector<'s> {
    src: &'s str,
    path: &'s Path,
    lines: LineIndex<'s>,
    /// Names for anonymous functions, keyed by span start
    /// (`const f = () => {}`, class methods).
    names: HashMap<u32, String>,
    /// Name spans for anonymous functions, same keys as `names`.
    name_spans: HashMap<u32, Span>,
    /// Span starts of functions that are method bodies.
    methods: HashSet<u32>,
    /// Child span → the enclosing span that holds only that child
    /// (declaration → `export ...`, declarator → `const ...;`, call → `call();`).
    /// Parents are visited first, so entries exist when a child is pushed.
    outer: HashMap<(u32, u32), Span>,
    include_text: bool,
    out: Vec<CodeNode>,
}

impl<'s> Collector<'s> {
    fn text(&self, span: Span) -> &'s str {
        &self.src[span.start as usize..span.end as usize]
    }

    /// Outermost span reachable through `outer`; `None` if the node is not
    /// a standalone statement / declaration / member.
    fn stmt_span(&self, span: Span) -> Option<Span> {
        let mut cur = *self.outer.get(&(span.start, span.end))?;
        // Parents only grow; a self-entry ends the chain. The bound is a guard.
        for _ in 0..64 {
            match self.outer.get(&(cur.start, cur.end)) {
                Some(next) if *next != cur => cur = *next,
                _ => break,
            }
        }
        Some(cur)
    }

    /// Record `parent` as the statement holding `child`. Equal spans are
    /// kept (`foo()` without `;` is still a statement) and end the chain.
    fn wrap(&mut self, child: Span, parent: Span) {
        self.outer.insert((child.start, child.end), parent);
    }

    fn push(&mut self, row: Row) {
        // Wrappers (`export`, `const x = ...;`, `f();`, class member) win;
        // otherwise a declaration is its own statement.
        let stmt = self.stmt_span(row.span).or(row.stmt_self.then_some(row.span));
        let (line, column) = self.lines.position(row.span.start as usize);
        let (end_line, end_column) = self.lines.position(row.span.end as usize);
        self.out.push(CodeNode {
            kind: row.kind,
            category: category(row.kind),
            lang: "js",
            name: row.name,
            args: row.args,
            generics: row.generics,
            text: if self.include_text { self.text(row.span).to_owned() } else { String::new() },
            file: self.path.to_path_buf(),
            start: row.span.start as usize,
            end: row.span.end as usize,
            name_span: row.name_span.map(pair),
            stmt_span: stmt.map(pair),
            line,
            column,
            end_line,
            end_column,
            meta: BTreeMap::new(),
            extra: row.extra,
        });
    }

    fn arg_value(&self, arg: &Argument) -> Value {
        match arg {
            Argument::StringLiteral(s) => Value::Str(s.value.display().to_string()),
            Argument::NumericLiteral(n) => Value::Num(n.value),
            Argument::BooleanLiteral(b) => Value::Bool(b.value),
            Argument::NullLiteral(_) => Value::Null,
            Argument::TemplateLiteral(t) if t.expressions.is_empty() => Value::Str(
                t.quasis
                    .iter()
                    .map(|q| q.value.cooked.map_or_else(|| q.value.raw.to_string(), |c| c.display().to_string()))
                    .collect::<String>(),
            ),
            // Callback bodies can be huge (`test('x', () => {...})`); the full
            // code is still in `text`, and the function itself is its own row.
            Argument::ArrowFunctionExpression(_) | Argument::FunctionExpression(_) => FN_PLACEHOLDER.into(),
            Argument::ClassExpression(_) => CLASS_PLACEHOLDER.into(),
            other => Value::Str(self.text(other.span()).to_owned()),
        }
    }

    fn type_params(&self, tp: Option<&TSTypeParameterDeclaration>) -> Vec<String> {
        tp.map(|tp| tp.params.iter().map(|p| self.text(p.span).to_owned()).collect()).unwrap_or_default()
    }

    fn name_for(&self, span: Span) -> String {
        self.names.get(&span.start).cloned().unwrap_or_else(|| "<anonymous>".to_owned())
    }
}

impl<'s> Collector<'s> {
    /// (name, renameable span): string-literal names (`export { a as "b-c" }`)
    /// are not renameable through `name`.
    fn export_name(&self, n: &ModuleExportName) -> (String, Option<Span>) {
        match n {
            ModuleExportName::StringLiteral(s) => (s.value.display().to_string(), None),
            other => (self.text(other.span()).to_owned(), Some(other.span())),
        }
    }

    /// Rows for `export { a, b as c }` (with or without `from`). Each
    /// specifier is its own row; one specifier alone is deletable as a statement.
    fn export_specifiers(&mut self, specs: &[ExportSpecifier], decl: Span, source: Option<String>) {
        for spec in specs {
            let (name, name_span) = self.export_name(&spec.local);
            let (exported, _) = self.export_name(&spec.exported);
            if specs.len() == 1 {
                self.wrap(spec.span, decl);
            }
            let mut row = Row::new("export", spec.span, name).named(name_span);
            row.extra.insert("exported".into(), Value::Str(exported));
            if let Some(src) = &source {
                row.extra.insert("source".into(), Value::Str(src.clone()));
            }
            self.push(row);
        }
    }
}

impl<'a> Visit<'a> for Collector<'_> {
    fn visit_import_declaration(&mut self, it: &ImportDeclaration<'a>) {
        let source = it.source.value.display().to_string();
        let specs: &[ImportDeclarationSpecifier] = it.specifiers.as_ref().map_or(&[], |v| v.as_slice());
        for spec in specs {
            let (row, local) = match spec {
                ImportDeclarationSpecifier::ImportSpecifier(s) => {
                    let (name, name_span) = self.export_name(&s.imported);
                    (Row::new("import", s.span, name).named(name_span), s.local.name.to_string())
                }
                ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => {
                    let mut row = Row::new("import", s.span, s.local.name.to_string()).named(Some(s.local.span));
                    row.extra.insert("default".into(), Value::Bool(true));
                    (row, s.local.name.to_string())
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => {
                    let mut row = Row::new("import", s.span, s.local.name.to_string()).named(Some(s.local.span));
                    row.extra.insert("namespace".into(), Value::Bool(true));
                    (row, s.local.name.to_string())
                }
            };
            let span = row.span;
            let mut row = row;
            row.extra.insert("source".into(), Value::Str(source.clone()));
            row.extra.insert("local".into(), Value::Str(local));
            row.extra.insert("specifiers".into(), Value::Num(specs.len() as f64));
            if specs.len() == 1 {
                // `import { a } from 'x';` alone: DELETE removes the whole line.
                self.wrap(span, it.span);
            }
            self.push(row);
        }
        walk::walk_import_declaration(self, it);
    }

    fn visit_export_named_declaration(&mut self, it: &ExportNamedDeclaration<'a>) {
        self.export_specifiers(&it.specifiers, it.span, None);
        walk::walk_export_named_declaration(self, it);
    }

    fn visit_export_from_declaration(&mut self, it: &ExportFromDeclaration<'a>) {
        self.export_specifiers(&it.specifiers, it.span, Some(it.source.value.display().to_string()));
        walk::walk_export_from_declaration(self, it);
    }

    fn visit_export_declaration(&mut self, it: &ExportDeclaration<'a>) {
        let d = it.declaration.span();
        self.wrap(d, it.span);
        walk::walk_export_declaration(self, it);
    }

    fn visit_export_default_declaration(&mut self, it: &ExportDefaultDeclaration<'a>) {
        let d = match &it.declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(f) => Some(f.span),
            ExportDefaultDeclarationKind::ClassDeclaration(c) => Some(c.span),
            _ => None,
        };
        if let Some(d) = d {
            self.wrap(d, it.span);
        }
        walk::walk_export_default_declaration(self, it);
    }

    fn visit_variable_declaration(&mut self, it: &VariableDeclaration<'a>) {
        // `const a = 1, b = 2`: deleting `a` alone would need comma surgery; not supported.
        if let [only] = it.declarations.as_slice() {
            self.wrap(only.span, it.span);
        }
        walk::walk_variable_declaration(self, it);
    }

    fn visit_expression_statement(&mut self, it: &ExpressionStatement<'a>) {
        let e = it.expression.span();
        self.wrap(e, it.span);
        walk::walk_expression_statement(self, it);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        // `a.b.get(x)`: `name` is the whole callee, but SET name renames only
        // `get`, so a method rename never drops the receiver.
        let (name_span, method) = match &it.callee {
            Expression::StaticMemberExpression(m) => (m.property.span, Some(m.property.name.to_string())),
            other => (other.span(), None),
        };
        let mut row = Row::new("call", it.span, self.text(it.callee.span()).to_owned()).named(Some(name_span));
        if let Some(m) = method {
            row.extra.insert("method".into(), Value::Str(m));
        }
        row.args = it.arguments.iter().map(|a| self.arg_value(a)).collect();
        if let Some(ta) = &it.type_arguments {
            row.generics = ta.params.iter().map(|t| self.text(t.span()).to_owned()).collect();
        }
        self.push(row);
        walk::walk_call_expression(self, it);
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        let (name, name_span) = match &it.id {
            Some(id) => (id.name.to_string(), Some(id.span)),
            None => (self.name_for(it.span), self.name_spans.get(&it.span.start).copied()),
        };
        let kind = if self.methods.contains(&it.span.start) { "method" } else { "function" };
        let mut row = Row::new(kind, it.span, name).named(name_span).statement(it.is_declaration());
        row.args = it.params.items.iter().map(|p| Value::Str(self.text(p.span).to_owned())).collect();
        row.generics = self.type_params(it.type_parameters.as_deref());
        row.extra.insert("async".into(), Value::Bool(it.r#async));
        row.extra.insert("generator".into(), Value::Bool(it.generator));
        self.push(row);
        walk::walk_function(self, it, flags);
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        let name_span = self.name_spans.get(&it.span.start).copied();
        let mut row = Row::new("arrow", it.span, self.name_for(it.span)).named(name_span);
        row.args = it.params.items.iter().map(|p| Value::Str(self.text(p.span).to_owned())).collect();
        row.generics = self.type_params(it.type_parameters.as_deref());
        row.extra.insert("async".into(), Value::Bool(it.r#async));
        self.push(row);
        walk::walk_arrow_function_expression(self, it);
    }

    fn visit_property_definition(&mut self, it: &PropertyDefinition<'a>) {
        let mut row = Row::new("field", it.span, self.text(it.key.span()).to_owned())
            .named(Some(it.key.span()))
            .statement(true);
        row.extra.insert("static".into(), Value::Bool(it.r#static));
        row.extra.insert("readonly".into(), Value::Bool(it.readonly));
        row.extra.insert("private".into(), Value::Bool(
            matches!(it.key, PropertyKey::PrivateIdentifier(_)) || it.accessibility == Some(TSAccessibility::Private)
        ));
        if let Some(annotation) = &it.type_annotation {
            row.extra.insert("type".into(), Value::Str(self.text(annotation.type_annotation.span()).to_owned()));
        }
        self.push(row);
        walk::walk_property_definition(self, it);
    }

    fn visit_accessor_property(&mut self, it: &AccessorProperty<'a>) {
        let mut row = Row::new("field", it.span, self.text(it.key.span()).to_owned())
            .named(Some(it.key.span()))
            .statement(true);
        row.extra.insert("static".into(), Value::Bool(it.r#static));
        row.extra.insert("readonly".into(), Value::Bool(false));
        row.extra.insert("private".into(), Value::Bool(
            matches!(it.key, PropertyKey::PrivateIdentifier(_)) || it.accessibility == Some(TSAccessibility::Private)
        ));
        if let Some(annotation) = &it.type_annotation {
            row.extra.insert("type".into(), Value::Str(self.text(annotation.type_annotation.span()).to_owned()));
        }
        self.push(row);
        walk::walk_accessor_property(self, it);
    }

    fn visit_method_definition(&mut self, it: &MethodDefinition<'a>) {
        let key = self.text(it.key.span()).to_owned();
        self.names.insert(it.value.span.start, key);
        self.name_spans.insert(it.value.span.start, it.key.span());
        self.methods.insert(it.value.span.start);
        // Deleting the method removes the whole member (`static async foo() {}`).
        self.wrap(it.value.span, it.span);
        walk::walk_method_definition(self, it);
    }

    fn visit_class(&mut self, it: &Class<'a>) {
        let name = it.id.as_ref().map_or_else(|| "<anonymous>".to_owned(), |id| id.name.to_string());
        let mut row = Row::new("class", it.span, name)
            .named(it.id.as_ref().map(|id| id.span))
            .statement(it.is_declaration());
        row.generics = self.type_params(it.type_parameters.as_deref());
        if let Some(h) = &it.heritage {
            // `extends Base<T>`: expression plus optional type arguments.
            let end = h.type_arguments.as_ref().map_or(h.expression.span().end, |t| t.span.end);
            let span = Span::new(h.expression.span().start, end);
            row.extra.insert("extends".into(), Value::Str(self.text(span).to_owned()));
        }
        if !it.implements.is_empty() {
            let list = it.implements.iter().map(|i| Value::Str(self.text(i.span).to_owned())).collect();
            row.extra.insert("implements".into(), Value::List(list));
        }
        row.extra.insert("abstract".into(), Value::Bool(it.r#abstract));
        self.push(row);
        walk::walk_class(self, it);
    }

    fn visit_ts_interface_declaration(&mut self, it: &TSInterfaceDeclaration<'a>) {
        let mut row = Row::new("interface", it.span, it.id.name.to_string()).named(Some(it.id.span)).statement(true);
        row.generics = self.type_params(it.type_parameters.as_deref());
        if !it.extends.is_empty() {
            let list = it.extends.iter().map(|h| Value::Str(self.text(h.span).to_owned())).collect();
            row.extra.insert("extends".into(), Value::List(list));
        }
        self.push(row);
        walk::walk_ts_interface_declaration(self, it);
    }

    fn visit_ts_type_alias_declaration(&mut self, it: &TSTypeAliasDeclaration<'a>) {
        let mut row = Row::new("typeAlias", it.span, it.id.name.to_string()).named(Some(it.id.span)).statement(true);
        row.generics = self.type_params(it.type_parameters.as_deref());
        self.push(row);
        walk::walk_ts_type_alias_declaration(self, it);
    }

    fn visit_ts_enum_declaration(&mut self, it: &TSEnumDeclaration<'a>) {
        let mut row = Row::new("enum", it.span, it.id.name.to_string()).named(Some(it.id.span)).statement(true);
        row.extra.insert("const".into(), Value::Bool(it.r#const));
        self.push(row);
        walk::walk_ts_enum_declaration(self, it);
    }

    fn visit_ts_namespace_declaration(&mut self, it: &TSNamespaceDeclaration<'a>) {
        self.push(Row::new("namespace", it.span, it.id.name.to_string()).named(Some(it.id.span)).statement(true));
        walk::walk_ts_namespace_declaration(self, it);
    }

    fn visit_ts_external_module_declaration(&mut self, it: &TSExternalModuleDeclaration<'a>) {
        // Named by a string literal: not renameable through `name`.
        self.push(Row::new("module", it.span, it.id.value.display().to_string()).statement(true));
        walk::walk_ts_external_module_declaration(self, it);
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        let name = self.text(it.id.span()).to_owned();
        if let Some(init) = &it.init
            && matches!(init, Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_))
        {
            self.names.insert(init.span().start, name.clone());
            self.name_spans.insert(init.span().start, it.id.span());
            // Deleting `const f = () => {}` by its arrow removes the declaration.
            self.wrap(init.span(), it.span);
        }
        self.push(Row::new("variable", it.span, name).named(Some(it.id.span())));
        walk::walk_variable_declarator(self, it);
    }
}
