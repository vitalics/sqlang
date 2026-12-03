use crate::Error;
use crate::node::Value;
use crate::project::{self, FieldPath};

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Kw(&'static str),
    Ident(String),
    Str(String),
    Num(f64),
    Op(&'static str),
    Eof,
}

const KEYWORDS: &[&str] = &[
    "SELECT", "AS", "FROM", "WHERE", "LIMIT", "AND", "OR", "NOT", "LIKE", "TRUE", "FALSE", "NULL",
    "ORDER", "BY", "ASC", "DESC", "IS", "JOIN", "INNER", "LEFT", "RIGHT", "FULL", "OUTER", "ON",
    "IN", "UPDATE", "SET", "DELETE", "INSERT", "INTO", "UPSERT", "VALUES", "BEFORE", "AFTER", "AT", "START",
    "END", "RENAME", "SYMBOL", "TO", "EXPLAIN", "ANALYZE", "GROUP", "HAVING",
];
const OPERATORS: &[&str] = &[
    "===", "!==", "==", "!=", "<=", ">=", "&&", "||", "<", ">", "=", "!", ".", ",", "(", ")", "[",
    "]", "*", "+", "-", "/",
];

fn tokenize(src: &str) -> Result<Vec<(Tok, usize)>, Error> {
    let chars: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
        } else if c == '-' && chars.get(i + 1) == Some(&'-') {
            // `-- comment` to end of line
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
        } else if c == '\'' || c == '"' || c == '`' {
            let start = i;
            i += 1;
            let mut s = String::new();
            while i < chars.len() && chars[i] != c {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    i += 1;
                    // `\n` `\t` `\r` for multi-line code in VALUES; any other
                    // escaped char is taken literally (`\'`, `\\`).
                    s.push(match chars[i] {
                        'n' => '\n',
                        't' => '\t',
                        'r' => '\r',
                        c => c,
                    });
                } else {
                    s.push(chars[i]);
                }
                i += 1;
            }
            if i >= chars.len() {
                return Err(Error::Syntax(format!("unterminated string at {start}")));
            }
            i += 1;
            out.push((Tok::Str(s), start));
        } else if c.is_ascii_digit() {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            let text: String = chars[start..i].iter().collect();
            let n = text
                .parse()
                .map_err(|_| Error::Syntax(format!("bad number '{text}' at {start}")))?;
            out.push((Tok::Num(n), start));
        } else if c.is_alphabetic() || c == '_' || c == '$' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_' || chars[i] == '$') {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let upper = word.to_ascii_uppercase();
            match KEYWORDS.iter().find(|k| **k == upper) {
                Some(k) => out.push((Tok::Kw(k), start)),
                None => out.push((Tok::Ident(word), start)),
            }
        } else {
            let rest: String = chars[i..chars.len().min(i + 3)].iter().collect();
            let op = OPERATORS
                .iter()
                .find(|o| rest.starts_with(**o))
                .ok_or_else(|| Error::Syntax(format!("unexpected character '{c}' at {i}")))?;
            out.push((Tok::Op(op), i));
            i += op.len();
        }
    }
    out.push((Tok::Eof, chars.len()));
    Ok(out)
}

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Literal(Value),
    Ident(String),
    Member(Box<Expr>, Box<Expr>),
    Not(Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Or,
    And,
    Eq,
    Ne,
    Like,
    Lt,
    Gt,
    Le,
    Ge,
    Add,
    Sub,
    Mul,
    Div,
}

impl BinOp {
    fn from_tok(t: &Tok) -> Option<(BinOp, u8)> {
        let s = match t {
            Tok::Op(s) | Tok::Kw(s) => *s,
            _ => return None,
        };
        Some(match s {
            "||" | "OR" => (BinOp::Or, 1),
            "&&" | "AND" => (BinOp::And, 2),
            "===" | "==" | "=" => (BinOp::Eq, 3),
            "!==" | "!=" => (BinOp::Ne, 3),
            "LIKE" => (BinOp::Like, 3),
            "<" => (BinOp::Lt, 4),
            ">" => (BinOp::Gt, 4),
            "<=" => (BinOp::Le, 4),
            ">=" => (BinOp::Ge, 4),
            "+" => (BinOp::Add, 5),
            "-" => (BinOp::Sub, 5),
            "*" => (BinOp::Mul, 6),
            "/" => (BinOp::Div, 6),
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    Asc,
    Desc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoinKind {
    Inner,
    /// LEFT OUTER: every row of the left side, right side NULL when unmatched.
    Left,
    /// RIGHT OUTER: every row of the joined side, left side NULL when unmatched.
    Right,
    /// FULL OUTER: unmatched rows of both sides.
    Full,
}

/// `[INNER | LEFT [OUTER] | RIGHT [OUTER] | FULL [OUTER]] JOIN <entity> [AS b] [IN '<glob>', ...] ON <expr>`
#[derive(Debug, Clone, PartialEq)]
pub struct Join {
    pub kind: JoinKind,
    pub entity: String,
    pub alias: String,
    /// `None` = same globs as the main `FROM`.
    pub from: Option<Vec<String>>,
    pub on: Expr,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Query {
    pub entity: String,
    pub alias: String,
    /// `(name, line, meta.path)` after the alias; `None` = default fields.
    /// Main-alias prefixes are stripped (`c.name` → `name`); join aliases
    /// stay as the first segment (`f.path` → `["f", "path"]`).
    pub fields: Option<Vec<FieldPath>>,
    pub from: Vec<String>,
    pub joins: Vec<Join>,
    pub filter: Option<Expr>,
    pub order_by: Option<(Expr, Dir)>,
    pub limit: Option<usize>,
    /// Aggregates in the field list, GROUP BY, HAVING. `None` = plain rows.
    pub group: Option<Grouping>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AggFunc {
    Count,
    Min,
    Max,
    Sum,
    Avg,
}

impl AggFunc {
    fn parse(name: &str) -> Option<AggFunc> {
        Some(match name.to_ascii_lowercase().as_str() {
            "count" => AggFunc::Count,
            "min" => AggFunc::Min,
            "max" => AggFunc::Max,
            "sum" => AggFunc::Sum,
            "avg" => AggFunc::Avg,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            AggFunc::Count => "count",
            AggFunc::Min => "min",
            AggFunc::Max => "max",
            AggFunc::Sum => "sum",
            AggFunc::Avg => "avg",
        }
    }
}

/// `count(*) AS n`: `arg` is `None` for `*`. `name` is the output key and
/// what HAVING / ORDER BY refer to.
#[derive(Debug, Clone, PartialEq)]
pub struct Aggregate {
    pub func: AggFunc,
    pub arg: Option<Expr>,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Grouping {
    pub aggregates: Vec<Aggregate>,
    pub by: Vec<Expr>,
    pub having: Option<Expr>,
}

/// Where `INSERT` puts code.
#[derive(Debug, Clone, PartialEq)]
pub enum Position {
    Start,
    End,
    /// Before / after the single node matched by the subquery, on its own lines.
    Before(Box<Query>),
    After(Box<Query>),
}

// One statement per parse: the size gap between variants does not matter.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum Statement {
    Select(Query),
    /// `EXPLAIN [ANALYZE] SELECT ...`: the plan, and with ANALYZE the counts and timings of a run.
    Explain { query: Query, analyze: bool },
    /// `UPDATE <entity> [AS a] FROM '<glob>' SET a.name = <expr>[, a.text = <expr>] [WHERE] [LIMIT]`
    Update { target: Query, sets: Vec<(String, Expr)> },
    /// `DELETE <entity> [AS a] FROM '<glob>' [WHERE] [LIMIT]`
    Delete { target: Query },
    /// `INSERT INTO '<file>' [AT START | AT END | BEFORE (SELECT ...) | AFTER (SELECT ...)] VALUES ('code', ...)`
    Insert { file: String, position: Position, values: Vec<String> },
    /// `UPSERT <entity> INTO '<file>' VALUES ('code', ...)`: replace the node
    /// with the same kind and name, or append when there is none.
    Upsert { entity: String, file: String, values: Vec<String> },
    /// `RENAME <entity> [AS a] FROM '<glob>' [WHERE ...] TO '<new>'` or
    /// `RENAME SYMBOL '<scip symbol>' TO '<new>'`: rewrite every occurrence of
    /// one semantic symbol (needs a SCIP index).
    Rename { target: RenameTarget, to: String },
}

#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum RenameTarget {
    /// The symbol of the rows a query matches (must be exactly one).
    Query(Query),
    Symbol(String),
}

/// Fields `UPDATE ... SET` can write.
/// `local`: the alias of an import (`gu` in `import { getUser as gu }`).
/// `args[N]`: one call argument / function parameter, by index.
pub const SETTABLE: &[&str] = &["name", "text", "local", "args[N]"];

struct Parser {
    toks: Vec<(Tok, usize)>,
    p: usize,
    /// Aggregates met in the field list of the query being parsed.
    aggs: Vec<Aggregate>,
}

impl Parser {
    fn peek2(&self) -> &Tok {
        &self.toks[(self.p + 1).min(self.toks.len() - 1)].0
    }

    /// `x IN (a, b, ...)` → `x = a OR x = b ...` (comparison precedence).
    fn in_list(&mut self, left: Expr) -> Result<Expr, Error> {
        self.expect(Tok::Op("("), "'(' after IN")?;
        let mut items = vec![self.expr(3)?];
        while self.eat(&Tok::Op(",")) {
            items.push(self.expr(3)?);
        }
        self.expect(Tok::Op(")"), "')' after IN list")?;
        Ok(items
            .into_iter()
            .map(|it| Expr::Binary(BinOp::Eq, Box::new(left.clone()), Box::new(it)))
            .reduce(|a, b| Expr::Binary(BinOp::Or, Box::new(a), Box::new(b)))
            .expect("at least one item"))
    }

    fn peek(&self) -> &Tok {
        &self.toks[self.p].0
    }

    fn pos(&self) -> usize {
        self.toks[self.p].1
    }

    fn bump(&mut self) -> Tok {
        let t = self.toks[self.p].0.clone();
        if t != Tok::Eof {
            self.p += 1;
        }
        t
    }

    fn eat(&mut self, t: &Tok) -> bool {
        if self.peek() == t {
            self.bump();
            true
        } else {
            false
        }
    }

    fn err<T>(&self, expected: &str) -> Result<T, Error> {
        Err(Error::Syntax(format!(
            "expected {expected} at {}, got {:?}",
            self.pos(),
            self.peek()
        )))
    }

    fn expect(&mut self, t: Tok, name: &str) -> Result<(), Error> {
        if self.eat(&t) { Ok(()) } else { self.err(name) }
    }

    fn primary(&mut self) -> Result<Expr, Error> {
        let mut expr = match self.bump() {
            Tok::Str(s) => Expr::Literal(Value::Str(s)),
            Tok::Num(n) => Expr::Literal(Value::Num(n)),
            Tok::Kw("TRUE") => Expr::Literal(Value::Bool(true)),
            Tok::Kw("FALSE") => Expr::Literal(Value::Bool(false)),
            Tok::Kw("NULL") => Expr::Literal(Value::Null),
            Tok::Ident(name) => Expr::Ident(name),
            Tok::Op("(") => {
                let e = self.expr(0)?;
                self.expect(Tok::Op(")"), "')'")?;
                e
            }
            // JS `!` binds to the operand; SQL `NOT` takes the whole comparison
            // (`NOT a = b` is `NOT (a = b)`), but not AND/OR.
            Tok::Op("!") => return Ok(Expr::Not(Box::new(self.primary()?))),
            // `-x` = `0 - x`.
            Tok::Op("-") => {
                let e = self.primary()?;
                return Ok(Expr::Binary(BinOp::Sub, Box::new(Expr::Literal(Value::Num(0.0))), Box::new(e)));
            }
            Tok::Kw("NOT") => return Ok(Expr::Not(Box::new(self.expr(2)?))),
            _ => {
                self.p -= 1;
                return self.err("expression");
            }
        };
        loop {
            if self.eat(&Tok::Op(".")) {
                let key = match self.bump() {
                    Tok::Ident(s) => s,
                    Tok::Kw(k) => k.to_ascii_lowercase(),
                    _ => return self.err("property name"),
                };
                expr = Expr::Member(Box::new(expr), Box::new(Expr::Literal(Value::Str(key))));
            } else if self.eat(&Tok::Op("[")) {
                let key = self.expr(0)?;
                self.expect(Tok::Op("]"), "']'")?;
                expr = Expr::Member(Box::new(expr), Box::new(key));
            } else {
                return Ok(expr);
            }
        }
    }

    fn expr(&mut self, min_prec: u8) -> Result<Expr, Error> {
        let mut left = self.primary()?;
        loop {
            // `x IS [NOT] NULL`, comparison precedence.
            if *self.peek() == Tok::Kw("IS") && 3 > min_prec {
                self.bump();
                let op = if self.eat(&Tok::Kw("NOT")) { BinOp::Ne } else { BinOp::Eq };
                self.expect(Tok::Kw("NULL"), "NULL after IS")?;
                left = Expr::Binary(op, Box::new(left), Box::new(Expr::Literal(Value::Null)));
                continue;
            }
            if *self.peek() == Tok::Kw("IN") && 3 > min_prec {
                self.bump();
                left = self.in_list(left)?;
                continue;
            }
            // `x NOT LIKE p`, `x NOT IN (...)`.
            if *self.peek() == Tok::Kw("NOT") && matches!(self.peek2(), Tok::Kw("LIKE" | "IN")) && 3 > min_prec {
                self.bump();
                left = if self.eat(&Tok::Kw("IN")) {
                    self.in_list(left)?
                } else {
                    self.bump();
                    Expr::Binary(BinOp::Like, Box::new(left), Box::new(self.expr(3)?))
                };
                left = Expr::Not(Box::new(left));
                continue;
            }
            let Some((op, prec)) = BinOp::from_tok(self.peek()) else { break };
            if prec <= min_prec {
                break;
            }
            self.bump();
            let right = self.expr(prec)?;
            left = Expr::Binary(op, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn string(&mut self) -> Result<String, Error> {
        match self.bump() {
            Tok::Str(s) => Ok(s),
            _ => {
                self.p -= 1;
                self.err("string")
            }
        }
    }

    fn globs(&mut self) -> Result<Vec<String>, Error> {
        let mut out = vec![self.string()?];
        while self.eat(&Tok::Op(",")) {
            out.push(self.string()?);
        }
        Ok(out)
    }

    fn ident(&mut self, what: &str) -> Result<String, Error> {
        match self.bump() {
            Tok::Ident(s) => Ok(s),
            Tok::Op("*") if what == "entity" => Ok("*".to_owned()),
            _ => {
                self.p -= 1;
                self.err(what)
            }
        }
    }

    fn join(&mut self) -> Result<Option<Join>, Error> {
        let kind = match self.peek() {
            Tok::Kw("JOIN") => JoinKind::Inner,
            Tok::Kw("INNER") => {
                self.bump();
                JoinKind::Inner
            }
            Tok::Kw(k @ ("LEFT" | "RIGHT" | "FULL")) => {
                let kind = match *k {
                    "LEFT" => JoinKind::Left,
                    "RIGHT" => JoinKind::Right,
                    _ => JoinKind::Full,
                };
                self.bump();
                self.eat(&Tok::Kw("OUTER"));
                kind
            }
            _ => return Ok(None),
        };
        self.expect(Tok::Kw("JOIN"), "JOIN")?;
        let entity = self.ident("entity")?;
        let alias = if self.eat(&Tok::Kw("AS")) { self.ident("alias")? } else { entity.clone() };
        let from = if self.eat(&Tok::Kw("IN")) { Some(self.globs()?) } else { None };
        self.expect(Tok::Kw("ON"), "ON")?;
        let on = self.expr(0)?;
        Ok(Some(Join { kind, entity, alias, from, on }))
    }

    /// `name, c.line, meta.path, *` up to the closing `)`. Alias prefix is optional.
    fn fields(&mut self, alias: &str) -> Result<Vec<FieldPath>, Error> {
        let mut out = Vec::new();
        loop {
            // `count(*) [AS n]`, `max(f.endLine - f.line) AS longest`, ...
            if let Tok::Ident(f) = self.peek().clone()
                && let Some(func) = AggFunc::parse(&f)
                && *self.peek2() == Tok::Op("(")
            {
                self.bump();
                self.bump();
                let arg = if self.eat(&Tok::Op("*")) {
                    if func != AggFunc::Count {
                        return Err(Error::Syntax(format!("{}(*) is not valid; only count(*)", func.as_str())));
                    }
                    None
                } else {
                    Some(self.expr(0)?)
                };
                self.expect(Tok::Op(")"), "')' after the aggregate argument")?;
                let name = if self.eat(&Tok::Kw("AS")) { self.ident("aggregate name")? } else { func.as_str().to_owned() };
                if name == alias || self.aggs.iter().any(|a| a.name == name) {
                    return Err(Error::Syntax(format!("aggregate name '{name}' is used twice; give it its own AS name")));
                }
                out.push(vec![name.clone()]);
                self.aggs.push(Aggregate { func, arg, name });
                if self.eat(&Tok::Op(")")) {
                    break;
                }
                self.expect(Tok::Op(","), "',' or ')'")?;
                continue;
            }
            let mut path = vec![match self.bump() {
                Tok::Ident(s) => s,
                Tok::Op("*") => "*".to_owned(),
                _ => {
                    self.p -= 1;
                    return self.err("field name");
                }
            }];
            loop {
                if self.eat(&Tok::Op(".")) {
                    match self.bump() {
                        Tok::Ident(s) => path.push(s),
                        Tok::Kw(k) => path.push(k.to_ascii_lowercase()),
                        _ => return self.err("field name"),
                    }
                } else if self.eat(&Tok::Op("[")) {
                    // `args[0]`: index segment, output key "args.0" / {"args": {"0": ...}}.
                    match self.bump() {
                        Tok::Num(n) if n >= 0.0 && n.fract() == 0.0 => path.push((n as usize).to_string()),
                        _ => return self.err("non-negative integer index"),
                    }
                    self.expect(Tok::Op("]"), "']'")?;
                } else {
                    break;
                }
            }
            if path.len() > 1 && path[0] == alias {
                path.remove(0);
            }
            out.push(path);
            if self.eat(&Tok::Op(")")) {
                break;
            }
            self.expect(Tok::Op(","), "',' or ')'")?;
        }
        // Validated after the joins are parsed: `f.path` may name a join alias.
        Ok(out)
    }

    fn query(&mut self) -> Result<Query, Error> {
        self.expect(Tok::Kw("SELECT"), "SELECT")?;
        let entity = match self.bump() {
            Tok::Ident(s) => s,
            Tok::Op("*") => "*".to_owned(),
            _ => return self.err("entity"),
        };
        let alias = if self.eat(&Tok::Kw("AS")) {
            match self.bump() {
                Tok::Ident(s) => s,
                _ => return self.err("alias"),
            }
        } else {
            entity.clone()
        };

        let fields = if self.eat(&Tok::Op("(")) { Some(self.fields(&alias)?) } else { None };

        // FROM is optional for reads: default every source file (like grep in
        // a repo). Write statements still require an explicit FROM.
        let from = if self.eat(&Tok::Kw("FROM")) { self.globs()? } else { vec!["*".to_owned()] };
        let mut joins = Vec::new();
        while let Some(j) = self.join()? {
            if j.alias == alias || joins.iter().any(|o: &Join| o.alias == j.alias) {
                return Err(Error::Syntax(format!("duplicate alias '{}': give each JOIN its own AS name", j.alias)));
            }
            joins.push(j);
        }
        if let Some(fields) = &fields {
            // With joins, a bare main alias `(c, f)` selects that whole side.
            let mut aliases: Vec<&str> = joins.iter().map(|j| j.alias.as_str()).collect();
            if !joins.is_empty() {
                aliases.push(&alias);
            }
            let agg_names: Vec<String> = self.aggs.iter().map(|a| a.name.clone()).collect();
            aliases.extend(agg_names.iter().map(String::as_str));
            project::validate(fields, &aliases)?;
        }

        let filter = if self.eat(&Tok::Kw("WHERE")) { Some(self.expr(0)?) } else { None };
        let mut by = Vec::new();
        if self.eat(&Tok::Kw("GROUP")) {
            self.expect(Tok::Kw("BY"), "BY after GROUP")?;
            by.push(self.expr(0)?);
            while self.eat(&Tok::Op(",")) {
                by.push(self.expr(0)?);
            }
        }
        let having = if self.eat(&Tok::Kw("HAVING")) { Some(self.expr(0)?) } else { None };
        let aggregates = std::mem::take(&mut self.aggs);
        if having.is_some() && aggregates.is_empty() && by.is_empty() {
            return Err(Error::Syntax("HAVING needs GROUP BY or an aggregate".into()));
        }
        let group = (!aggregates.is_empty() || !by.is_empty()).then_some(Grouping { aggregates, by, having });
        let order_by = if self.eat(&Tok::Kw("ORDER")) {
            self.expect(Tok::Kw("BY"), "BY")?;
            let e = self.expr(0)?;
            let dir = if self.eat(&Tok::Kw("DESC")) {
                Dir::Desc
            } else {
                self.eat(&Tok::Kw("ASC"));
                Dir::Asc
            };
            Some((e, dir))
        } else {
            None
        };
        let limit = if self.eat(&Tok::Kw("LIMIT")) {
            match self.bump() {
                Tok::Num(n) if n >= 0.0 && n.fract() == 0.0 => Some(n as usize),
                _ => return self.err("non-negative integer"),
            }
        } else {
            None
        };
        self.expect(Tok::Eof, "end of query")?;
        Ok(Query { entity, alias, fields, from, joins, filter, order_by, limit, group })
    }
}

impl Parser {
    fn entity_alias(&mut self) -> Result<(String, String), Error> {
        let entity = self.ident("entity")?;
        let alias = if self.eat(&Tok::Kw("AS")) { self.ident("alias")? } else { entity.clone() };
        Ok((entity, alias))
    }

    fn tail_where_limit(&mut self) -> Result<(Option<Expr>, Option<usize>), Error> {
        let filter = if self.eat(&Tok::Kw("WHERE")) { Some(self.expr(0)?) } else { None };
        let limit = if self.eat(&Tok::Kw("LIMIT")) {
            match self.bump() {
                Tok::Num(n) if n >= 0.0 && n.fract() == 0.0 => Some(n as usize),
                _ => return self.err("non-negative integer"),
            }
        } else {
            None
        };
        Ok((filter, limit))
    }

    fn target(&mut self) -> Result<Query, Error> {
        let (entity, alias) = self.entity_alias()?;
        self.expect(Tok::Kw("FROM"), "FROM")?;
        let from = self.globs()?;
        Ok(Query { entity, alias, fields: None, from, joins: Vec::new(), filter: None, order_by: None, limit: None, group: None })
    }

    fn values(&mut self) -> Result<Vec<String>, Error> {
        self.expect(Tok::Kw("VALUES"), "VALUES")?;
        self.expect(Tok::Op("("), "'('")?;
        let mut out = vec![self.string()?];
        while self.eat(&Tok::Op(",")) {
            out.push(self.string()?);
        }
        self.expect(Tok::Op(")"), "')'")?;
        Ok(out)
    }

    /// `(SELECT <entity> [AS a] [FROM '<glob>'] [WHERE ...])`; FROM defaults to the INSERT file.
    fn anchor(&mut self, file: &str) -> Result<Box<Query>, Error> {
        self.expect(Tok::Op("("), "'(' before the anchor SELECT")?;
        self.expect(Tok::Kw("SELECT"), "SELECT")?;
        let (entity, alias) = self.entity_alias()?;
        let from = if self.eat(&Tok::Kw("FROM")) { self.globs()? } else { vec![file.to_owned()] };
        let filter = if self.eat(&Tok::Kw("WHERE")) { Some(self.expr(0)?) } else { None };
        self.expect(Tok::Op(")"), "')' after the anchor SELECT")?;
        Ok(Box::new(Query { entity, alias, fields: None, from, joins: Vec::new(), filter, order_by: None, limit: None, group: None }))
    }

    fn statement(&mut self) -> Result<Statement, Error> {
        let st = match self.peek() {
            Tok::Kw("SELECT") => return self.query().map(Statement::Select),
            Tok::Kw("EXPLAIN") => {
                self.bump();
                let analyze = self.eat(&Tok::Kw("ANALYZE"));
                if *self.peek() != Tok::Kw("SELECT") {
                    return self.err("SELECT after EXPLAIN (write statements: run them without --write to see the diff)");
                }
                return Ok(Statement::Explain { query: self.query()?, analyze });
            }
            Tok::Kw("UPDATE") => {
                self.bump();
                let mut target = self.target()?;
                self.expect(Tok::Kw("SET"), "SET")?;
                let mut sets = Vec::new();
                loop {
                    let first = self.ident("field")?;
                    let field = if self.eat(&Tok::Op(".")) {
                        if first != target.alias {
                            return Err(Error::Syntax(format!("SET {first}.…: '{first}' is not the UPDATE alias")));
                        }
                        self.ident("field")?
                    } else {
                        first
                    };
                    // `args[N]`: one argument / parameter, encoded as "args[N]".
                    let field = if field == "args" {
                        if !self.eat(&Tok::Op("[")) {
                            return Err(Error::Syntax("SET args needs an index: args[0], args[1], ...".into()));
                        }
                        let n = match self.bump() {
                            Tok::Num(n) if n >= 0.0 && n.fract() == 0.0 => n as usize,
                            _ => return self.err("non-negative integer index"),
                        };
                        self.expect(Tok::Op("]"), "']'")?;
                        format!("args[{n}]")
                    } else {
                        field
                    };
                    if !field.starts_with("args[") && !SETTABLE.contains(&field.as_str()) {
                        return Err(Error::Syntax(format!(
                            "cannot SET '{field}': settable fields are {}",
                            SETTABLE.join(", ")
                        )));
                    }
                    self.expect(Tok::Op("="), "'='")?;
                    sets.push((field, self.expr(0)?));
                    if !self.eat(&Tok::Op(",")) {
                        break;
                    }
                }
                (target.filter, target.limit) = self.tail_where_limit()?;
                Statement::Update { target, sets }
            }
            Tok::Kw("DELETE") => {
                self.bump();
                let mut target = self.target()?;
                (target.filter, target.limit) = self.tail_where_limit()?;
                Statement::Delete { target }
            }
            Tok::Kw("INSERT") => {
                self.bump();
                self.expect(Tok::Kw("INTO"), "INTO")?;
                let file = self.string()?;
                let position = if self.eat(&Tok::Kw("AT")) {
                    match self.bump() {
                        Tok::Kw("START") => Position::Start,
                        Tok::Kw("END") => Position::End,
                        _ => return self.err("START or END"),
                    }
                } else if self.eat(&Tok::Kw("BEFORE")) {
                    Position::Before(self.anchor(&file)?)
                } else if self.eat(&Tok::Kw("AFTER")) {
                    Position::After(self.anchor(&file)?)
                } else {
                    Position::End
                };
                let values = self.values()?;
                Statement::Insert { file, position, values }
            }
            Tok::Kw("RENAME") => {
                self.bump();
                let target = if self.eat(&Tok::Kw("SYMBOL")) {
                    RenameTarget::Symbol(self.string()?)
                } else {
                    let mut q = self.target()?;
                    q.filter = if self.eat(&Tok::Kw("WHERE")) { Some(self.expr(0)?) } else { None };
                    RenameTarget::Query(q)
                };
                self.expect(Tok::Kw("TO"), "TO")?;
                let to = self.string()?;
                if to.is_empty() || to.chars().any(char::is_whitespace) {
                    return Err(Error::Syntax(format!("RENAME ... TO '{to}': expected a single identifier")));
                }
                Statement::Rename { target, to }
            }
            Tok::Kw("UPSERT") => {
                self.bump();
                let entity = self.ident("entity")?;
                self.expect(Tok::Kw("INTO"), "INTO")?;
                let file = self.string()?;
                let values = self.values()?;
                Statement::Upsert { entity, file, values }
            }
            _ => return self.err("SELECT, EXPLAIN, UPDATE, DELETE, INSERT, UPSERT or RENAME"),
        };
        self.expect(Tok::Eof, "end of statement")?;
        Ok(st)
    }
}

/// Parse a read-only query. Write statements are rejected here; use
/// [`parse_statement`] to accept them.
pub fn parse(src: &str) -> Result<Query, Error> {
    match parse_statement(src)? {
        Statement::Select(q) => Ok(q),
        Statement::Explain { .. } => Err(Error::Syntax("EXPLAIN is not a row query; run it with sqlang_core::explain".into())),
        _ => Err(Error::Syntax("this is a write statement; run it with --write / the mutate tool".into())),
    }
}

pub fn parse_statement(src: &str) -> Result<Statement, Error> {
    let src = src.trim().trim_end_matches(';');
    Parser { toks: tokenize(src)?, p: 0, aggs: Vec::new() }.statement()
}
