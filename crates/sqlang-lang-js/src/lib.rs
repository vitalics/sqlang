//! JavaScript / TypeScript backend for SQL-lang, built on the oxc parser.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Argument, ArrowFunctionExpression, CallExpression, Class, Expression, Function,
    MethodDefinition, VariableDeclarator,
};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_span::{GetSpan, SourceType, Span};
use oxc_syntax::scope::ScopeFlags;
use sqlang_core::{CodeNode, Language, LineIndex, NodeKind, Value};

/// Value of a function / class argument in `args`.
pub const FN_PLACEHOLDER: &str = "<fn>";
pub const CLASS_PLACEHOLDER: &str = "<class>";

pub struct JavaScript;

impl Language for JavaScript {
    fn id(&self) -> &'static str {
        "js"
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["js", "mjs", "cjs", "jsx", "ts", "mts", "cts", "tsx"]
    }

    fn extract(&self, path: &Path, source: &str) -> Result<Vec<CodeNode>, String> {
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
            out: Vec::new(),
        };
        v.visit_program(&ret.program);
        Ok(v.out)
    }
}

struct Collector<'s> {
    src: &'s str,
    path: &'s Path,
    lines: LineIndex<'s>,
    /// Names for anonymous functions, keyed by span start
    /// (`const f = () => {}`, class methods).
    names: HashMap<u32, String>,
    out: Vec<CodeNode>,
}

impl<'s> Collector<'s> {
    fn text(&self, span: Span) -> &'s str {
        &self.src[span.start as usize..span.end as usize]
    }

    fn push(&mut self, kind: NodeKind, span: Span, name: String, args: Vec<Value>) {
        self.push_extra(kind, span, name, args, BTreeMap::new());
    }

    fn push_extra(
        &mut self,
        kind: NodeKind,
        span: Span,
        name: String,
        args: Vec<Value>,
        extra: BTreeMap<String, Value>,
    ) {
        let (line, column) = self.lines.position(span.start as usize);
        let (end_line, end_column) = self.lines.position(span.end as usize);
        self.out.push(CodeNode {
            kind,
            lang: "js",
            name,
            args,
            text: self.text(span).to_owned(),
            file: self.path.to_path_buf(),
            line,
            column,
            end_line,
            end_column,
            meta: BTreeMap::new(),
            extra,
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

    fn name_for(&self, span: Span) -> String {
        self.names.get(&span.start).cloned().unwrap_or_else(|| "<anonymous>".to_owned())
    }
}

impl<'a> Visit<'a> for Collector<'_> {
    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        let args = it.arguments.iter().map(|a| self.arg_value(a)).collect();
        let name = self.text(it.callee.span()).to_owned();
        self.push(NodeKind::Call, it.span, name, args);
        walk::walk_call_expression(self, it);
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        let name = match &it.id {
            Some(id) => id.name.to_string(),
            None => self.name_for(it.span),
        };
        let params = it.params.items.iter().map(|p| Value::Str(self.text(p.span).to_owned())).collect();
        let mut extra = BTreeMap::new();
        extra.insert("async".into(), Value::Bool(it.r#async));
        extra.insert("generator".into(), Value::Bool(it.generator));
        self.push_extra(NodeKind::Function, it.span, name, params, extra);
        walk::walk_function(self, it, flags);
    }

    fn visit_arrow_function_expression(&mut self, it: &ArrowFunctionExpression<'a>) {
        let name = self.name_for(it.span);
        let params = it.params.items.iter().map(|p| Value::Str(self.text(p.span).to_owned())).collect();
        let mut extra = BTreeMap::new();
        extra.insert("async".into(), Value::Bool(it.r#async));
        extra.insert("arrow".into(), Value::Bool(true));
        self.push_extra(NodeKind::Function, it.span, name, params, extra);
        walk::walk_arrow_function_expression(self, it);
    }

    fn visit_method_definition(&mut self, it: &MethodDefinition<'a>) {
        let key = self.text(it.key.span()).to_owned();
        self.names.insert(it.value.span.start, key);
        walk::walk_method_definition(self, it);
    }

    fn visit_class(&mut self, it: &Class<'a>) {
        let name = it.id.as_ref().map_or_else(|| "<anonymous>".to_owned(), |id| id.name.to_string());
        self.push(NodeKind::Class, it.span, name, Vec::new());
        walk::walk_class(self, it);
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        let name = self.text(it.id.span()).to_owned();
        if let Some(init) = &it.init
            && matches!(init, Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_))
        {
            self.names.insert(init.span().start, name.clone());
        }
        self.push(NodeKind::Variable, it.span, name, Vec::new());
        walk::walk_variable_declarator(self, it);
    }
}
