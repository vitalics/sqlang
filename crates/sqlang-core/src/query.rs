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
    "IN",
];
const OPERATORS: &[&str] = &[
    "===", "!==", "==", "!=", "<=", ">=", "&&", "||", "<", ">", "=", "!", ".", ",", "(", ")", "[",
    "]", "*",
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
                }
                s.push(chars[i]);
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
}

struct Parser {
    toks: Vec<(Tok, usize)>,
    p: usize,
}

impl Parser {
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
            let mut path = vec![match self.bump() {
                Tok::Ident(s) => s,
                Tok::Op("*") => "*".to_owned(),
                _ => {
                    self.p -= 1;
                    return self.err("field name");
                }
            }];
            while self.eat(&Tok::Op(".")) {
                match self.bump() {
                    Tok::Ident(s) => path.push(s),
                    Tok::Kw(k) => path.push(k.to_ascii_lowercase()),
                    _ => return self.err("field name"),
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

        self.expect(Tok::Kw("FROM"), "FROM")?;
        let from = self.globs()?;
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
            project::validate(fields, &aliases)?;
        }

        let filter = if self.eat(&Tok::Kw("WHERE")) { Some(self.expr(0)?) } else { None };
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
        Ok(Query { entity, alias, fields, from, joins, filter, order_by, limit })
    }
}

pub fn parse(src: &str) -> Result<Query, Error> {
    let src = src.trim().trim_end_matches(';');
    Parser { toks: tokenize(src)?, p: 0 }.query()
}
