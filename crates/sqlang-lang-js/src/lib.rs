//! JavaScript / TypeScript backend for SQL-lang, built on the oxc parser.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Argument, ArrowFunctionExpression, CallExpression, Class, Expression, Function,
    MethodDefinition, TSEnumDeclaration, TSExternalModuleDeclaration, TSInterfaceDeclaration, TSNamespaceDeclaration,
    TSTypeAliasDeclaration, TSTypeParameterDeclaration, VariableDeclarator,
};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_span::{GetSpan, SourceType, Span};
use oxc_syntax::scope::ScopeFlags;
use sqlang_core::{Category, CodeNode, KindDef, Language, LineIndex, Value};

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
    KindDef::new("namespace", Category::Module, "TS namespace: namespace X {}"),
    KindDef::new("module", Category::Module, "TS ambient module: declare module 'x' {}"),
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
            methods: HashSet::new(),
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
    args: Vec<Value>,
    generics: Vec<String>,
    extra: BTreeMap<String, Value>,
}

impl Row {
    fn new(kind: &'static str, span: Span, name: String) -> Self {
        Row { kind, span, name, args: Vec::new(), generics: Vec::new(), extra: BTreeMap::new() }
    }
}

struct Collector<'s> {
    src: &'s str,
    path: &'s Path,
    lines: LineIndex<'s>,
    /// Names for anonymous functions, keyed by span start
    /// (`const f = () => {}`, class methods).
    names: HashMap<u32, String>,
    /// Span starts of functions that are method bodies.
    methods: HashSet<u32>,
    include_text: bool,
    out: Vec<CodeNode>,
}

impl<'s> Collector<'s> {
    fn text(&self, span: Span) -> &'s str {
        &self.src[span.start as usize..span.end as usize]
    }

    fn push(&mut self, row: Row) {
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

impl<'a> Visit<'a> for Collector<'_> {
    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        let mut row = Row::new("call", it.span, self.text(it.callee.span()).to_owned());
        row.args = it.arguments.iter().map(|a| self.arg_value(a)).collect();
        if let Some(ta) = &it.type_arguments {
            row.generics = ta.params.iter().map(|t| self.text(t.span()).to_owned()).collect();
        }
        self.push(row);
        walk::walk_call_expression(self, it);
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        let name = match &it.id {
            Some(id) => id.name.to_string(),
            None => self.name_for(it.span),
        };
        let kind = if self.methods.contains(&it.span.start) { "method" } else { "function" };
        let mut row = Row::new(kind, it.span, name);
        row.args = it.params.items.iter().map(|p| Value::Str(self.text(p.span).to_owned())).collect();
        row.generics = self.type_params(it.type_parameters.as_deref());
        row.extra.insert("async".into(), Value::Bool(it.r#async));
        row.extra.insert("generator".into(), Value::Bool(it.generator));
        self.push(row);
        walk::walk_function(self, it, flags);
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        let mut row = Row::new("arrow", it.span, self.name_for(it.span));
        row.args = it.params.items.iter().map(|p| Value::Str(self.text(p.span).to_owned())).collect();
        row.generics = self.type_params(it.type_parameters.as_deref());
        row.extra.insert("async".into(), Value::Bool(it.r#async));
        self.push(row);
        walk::walk_arrow_function_expression(self, it);
    }

    fn visit_method_definition(&mut self, it: &MethodDefinition<'a>) {
        let key = self.text(it.key.span()).to_owned();
        self.names.insert(it.value.span.start, key);
        self.methods.insert(it.value.span.start);
        walk::walk_method_definition(self, it);
    }

    fn visit_class(&mut self, it: &Class<'a>) {
        let name = it.id.as_ref().map_or_else(|| "<anonymous>".to_owned(), |id| id.name.to_string());
        let mut row = Row::new("class", it.span, name);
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
        let mut row = Row::new("interface", it.span, it.id.name.to_string());
        row.generics = self.type_params(it.type_parameters.as_deref());
        if !it.extends.is_empty() {
            let list = it.extends.iter().map(|h| Value::Str(self.text(h.span).to_owned())).collect();
            row.extra.insert("extends".into(), Value::List(list));
        }
        self.push(row);
        walk::walk_ts_interface_declaration(self, it);
    }

    fn visit_ts_type_alias_declaration(&mut self, it: &TSTypeAliasDeclaration<'a>) {
        let mut row = Row::new("typeAlias", it.span, it.id.name.to_string());
        row.generics = self.type_params(it.type_parameters.as_deref());
        self.push(row);
        walk::walk_ts_type_alias_declaration(self, it);
    }

    fn visit_ts_enum_declaration(&mut self, it: &TSEnumDeclaration<'a>) {
        let mut row = Row::new("enum", it.span, it.id.name.to_string());
        row.extra.insert("const".into(), Value::Bool(it.r#const));
        self.push(row);
        walk::walk_ts_enum_declaration(self, it);
    }

    fn visit_ts_namespace_declaration(&mut self, it: &TSNamespaceDeclaration<'a>) {
        self.push(Row::new("namespace", it.span, it.id.name.to_string()));
        walk::walk_ts_namespace_declaration(self, it);
    }

    fn visit_ts_external_module_declaration(&mut self, it: &TSExternalModuleDeclaration<'a>) {
        self.push(Row::new("module", it.span, it.id.value.display().to_string()));
        walk::walk_ts_external_module_declaration(self, it);
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        let name = self.text(it.id.span()).to_owned();
        if let Some(init) = &it.init
            && matches!(init, Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_))
        {
            self.names.insert(init.span().start, name.clone());
        }
        self.push(Row::new("variable", it.span, name));
        walk::walk_variable_declarator(self, it);
    }
}
