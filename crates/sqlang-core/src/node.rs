use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Dynamic value used by WHERE / ORDER BY evaluation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Value {
    Null,
    Bool(bool),
    #[serde(serialize_with = "num")]
    Num(f64),
    Str(String),
    List(Vec<Value>),
    Map(BTreeMap<String, Value>),
}

/// Integral numbers serialize without `.0` (`229`, not `229.0`).
fn num<S: serde::Serializer>(n: &f64, s: S) -> Result<S::Ok, S::Error> {
    if n.fract() == 0.0 && n.abs() < 9.0e15 { s.serialize_i64(*n as i64) } else { s.serialize_f64(*n) }
}

impl Value {
    pub fn truthy(&self) -> bool {
        match self {
            Value::Null => false,
            Value::Bool(b) => *b,
            Value::Num(n) => *n != 0.0 && !n.is_nan(),
            Value::Str(s) => !s.is_empty(),
            Value::List(_) | Value::Map(_) => true,
        }
    }

    /// JS-like member access: `obj.key`, `list[0]`, `.length`.
    pub fn get(&self, key: &Value) -> Value {
        match (self, key) {
            (Value::List(items), Value::Num(i)) if *i >= 0.0 => {
                items.get(*i as usize).cloned().unwrap_or(Value::Null)
            }
            (Value::List(items), Value::Str(k)) if k == "length" => Value::Num(items.len() as f64),
            // Index from a field path segment: `(args[0])` → key "0".
            (Value::List(items), Value::Str(k)) if k.parse::<usize>().is_ok() => {
                items.get(k.parse::<usize>().unwrap_or(usize::MAX)).cloned().unwrap_or(Value::Null)
            }
            (Value::Str(s), Value::Str(k)) if k == "length" => Value::Num(s.chars().count() as f64),
            (Value::Map(m), Value::Str(k)) => m.get(k).cloned().unwrap_or(Value::Null),
            _ => Value::Null,
        }
    }

    /// Borrowing form of [`Value::get`] for keys that select a stored value
    /// (map key, list index). `None` for computed keys (`length`) and misses.
    pub fn get_ref(&self, key: &Value) -> Option<&Value> {
        match (self, key) {
            (Value::List(items), Value::Num(i)) if *i >= 0.0 => items.get(*i as usize),
            (Value::List(_), Value::Str(k)) if k == "length" => None,
            (Value::List(items), Value::Str(k)) => k.parse::<usize>().ok().and_then(|i| items.get(i)),
            (Value::Map(m), Value::Str(k)) => m.get(k),
            _ => None,
        }
    }

    /// Ordering only between same-typed scalars; anything else is incomparable.
    pub fn compare(&self, other: &Value) -> Option<Ordering> {
        match (self, other) {
            (Value::Num(a), Value::Num(b)) => a.partial_cmp(b),
            (Value::Str(a), Value::Str(b)) => Some(a.cmp(b)),
            (Value::Bool(a), Value::Bool(b)) => Some(a.cmp(b)),
            _ => None,
        }
    }
}

impl From<&str> for Value {
    fn from(s: &str) -> Self {
        Value::Str(s.to_owned())
    }
}
impl From<String> for Value {
    fn from(s: String) -> Self {
        Value::Str(s)
    }
}

/// Portable, language-agnostic grouping of node kinds. Fixed set owned by the
/// core, so `SELECT type ...` works the same in every language.
/// Language-specific kinds (`class`, `struct`, `trait`, ...) map onto these.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Category {
    /// Function / method / macro invocation.
    Call,
    /// Anything callable that is defined: function, method, lambda, closure.
    Function,
    /// Type definitions: class, struct, interface, trait, enum, union, type alias.
    Type,
    /// Bindings: variables, constants, fields declared as statements.
    Variable,
    /// Grouping scopes: module, namespace, package, impl block.
    Module,
    /// Links between files: imports and re-exports (`import { a } from 'x'`,
    /// `export { a }`). Renaming a symbol touches these too.
    Import,
}

impl Category {
    pub const ALL: [Category; 6] = [
        Category::Call,
        Category::Function,
        Category::Type,
        Category::Variable,
        Category::Module,
        Category::Import,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Category::Call => "call",
            Category::Function => "function",
            Category::Type => "type",
            Category::Variable => "variable",
            Category::Module => "module",
            Category::Import => "import",
        }
    }

    pub fn parse(s: &str) -> Option<Category> {
        Category::ALL.into_iter().find(|c| c.as_str() == s)
    }
}

/// One row of the virtual table produced from source files.
#[derive(Debug, Clone, Serialize)]
pub struct CodeNode {
    /// Language-specific kind, one of the backend's [`crate::KindDef`] names
    /// (`class`, `struct`, `interface`, `method`, ...).
    pub kind: &'static str,
    /// Portable category of `kind`.
    pub category: Category,
    /// Language id of the backend that produced the node (e.g. "js").
    pub lang: &'static str,
    pub name: String,
    /// Call: literal values of arguments (or source text). Function: parameter names.
    pub args: Vec<Value>,
    /// Generic type parameters on definitions (`["T", "K extends keyof T"]`),
    /// explicit type arguments on calls (`foo<string>()` → `["string"]`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub generics: Vec<String>,
    pub text: String,
    pub file: PathBuf,
    /// Byte range of `text` in the file (`text == source[start..end]`).
    /// Lets the cache store offsets instead of text.
    #[serde(skip)]
    pub start: usize,
    #[serde(skip)]
    pub end: usize,
    /// Byte range of the name in the source, for `UPDATE ... SET x.name`.
    /// `None` when the node has no renameable name (anonymous, string-named).
    #[serde(skip)]
    pub name_span: Option<(usize, usize)>,
    /// Byte range of the whole statement that holds only this node
    /// (`export function f() {}`, `const x = 1;`, `foo();`, a class member).
    /// `DELETE` removes this range; `None` = not deletable on its own.
    #[serde(skip)]
    pub stmt_span: Option<(usize, usize)>,
    /// 1-based line / column (column counted in chars) of the first char.
    pub line: usize,
    pub column: usize,
    /// 1-based position just past the last char (exclusive end).
    pub end_line: usize,
    pub end_column: usize,
    /// File metadata, filled by the core (backends leave it empty).
    /// Reachable as `alias.meta.<key>`: path, size, created, modified, mode, rights.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub meta: BTreeMap<String, Value>,
    /// Language-specific fields, reachable as `alias.extra.<key>`.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub extra: BTreeMap<String, Value>,
}

impl CodeNode {
    /// Only the given top-level fields: enough to evaluate expressions that
    /// read just those, without copying args / meta / extra / text per row.
    pub fn to_value_fields(&self, fields: &[String]) -> Value {
        let Value::Map(full) = self.to_value_keys(Some(fields)) else { unreachable!() };
        Value::Map(full)
    }

    pub fn to_value(&self) -> Value {
        self.to_value_keys(None)
    }

    fn to_value_keys(&self, only: Option<&[String]>) -> Value {
        let want = |k: &str| only.is_none_or(|o| o.iter().any(|f| f == k));
        let mut m = BTreeMap::new();
        macro_rules! put {
            ($k:expr, $v:expr) => {
                if want($k) {
                    m.insert($k.into(), $v);
                }
            };
        }
        put!("kind", self.kind.into());
        put!("category", self.category.as_str().into());
        put!("lang", self.lang.into());
        put!("name", self.name.clone().into());
        put!("args", Value::List(self.args.clone()));
        put!("generics", Value::List(self.generics.iter().map(|g| g.as_str().into()).collect()));
        put!("text", self.text.clone().into());
        if want("path") || want("file") {
            let file = self.file.to_string_lossy().into_owned();
            // Relative path (filled from meta by the core); absolute file as fallback.
            put!("path", self.meta.get("path").cloned().unwrap_or_else(|| file.clone().into()));
            put!("file", file.into());
        }
        put!("line", Value::Num(self.line as f64));
        put!("column", Value::Num(self.column as f64));
        put!("endLine", Value::Num(self.end_line as f64));
        put!("endColumn", Value::Num(self.end_column as f64));
        put!("meta", Value::Map(self.meta.clone()));
        put!("extra", Value::Map(self.extra.clone()));
        Value::Map(m)
    }
}

/// Converts byte offsets to 1-based (line, column). Shared helper for backends.
pub struct LineIndex<'s> {
    src: &'s str,
    starts: Vec<usize>,
    /// UTF-8 continuation bytes let us count character columns without
    /// rescanning a long line for every nested AST node.
    continuation_bytes: Vec<usize>,
}

impl<'s> LineIndex<'s> {
    pub fn new(src: &'s str) -> Self {
        let mut starts = vec![0];
        starts.extend(src.match_indices('\n').map(|(i, _)| i + 1));
        let continuation_bytes = src
            .bytes()
            .enumerate()
            .filter_map(|(i, byte)| (byte & 0b1100_0000 == 0b1000_0000).then_some(i))
            .collect();
        LineIndex { src, starts, continuation_bytes }
    }

    pub fn position(&self, offset: usize) -> (usize, usize) {
        debug_assert!(self.src.is_char_boundary(offset));
        let line = self.starts.partition_point(|&s| s <= offset);
        let line_start = self.starts[line - 1];
        let continuations = self.continuation_bytes.partition_point(|&i| i < offset)
            - self.continuation_bytes.partition_point(|&i| i < line_start);
        let column = offset - line_start - continuations + 1;
        (line, column)
    }
}
