use std::cmp::Ordering;

use crate::Error;
use crate::node::Value;
use crate::query::{BinOp, Expr};

/// Alias → current row. One binding for plain queries, one per side for joins
/// (an unmatched OUTER side is bound to `Null`).
pub struct Scope<'a> {
    pub bindings: &'a [(&'a str, &'a Value)],
}

impl<'a> Scope<'a> {
    pub fn lookup(&self, name: &str) -> Option<&'a Value> {
        self.bindings.iter().find(|(a, _)| *a == name).map(|(_, v)| *v)
    }
}

/// Aliases an expression reads. Used to push WHERE parts down to one side
/// and to pick a hash key for `ON a.x = b.y`.
pub fn idents(expr: &Expr, out: &mut Vec<String>) {
    match expr {
        Expr::Literal(_) => {}
        Expr::Ident(n) => {
            if !out.contains(n) {
                out.push(n.clone());
            }
        }
        Expr::Member(o, k) => {
            idents(o, out);
            idents(k, out);
        }
        Expr::Not(e) => idents(e, out),
        Expr::Binary(_, l, r) => {
            idents(l, out);
            idents(r, out);
        }
    }
}

/// Top-level fields of `alias` an expression reads (`c.name`, `c.extra.x` →
/// name, extra). `None` when it uses the whole row or a computed key.
pub fn alias_fields(expr: &Expr, alias: &str, out: &mut Vec<String>) -> Option<()> {
    match expr {
        Expr::Literal(_) => Some(()),
        Expr::Ident(n) if n == alias => None, // whole row
        Expr::Ident(_) => Some(()),
        Expr::Member(..) => {
            // Walk to the root of the chain; the key right above the root is the field.
            let mut cur: &Expr = expr;
            let mut first_key: Option<&Expr> = None;
            while let Expr::Member(o, k) = cur {
                first_key = Some(k);
                cur = o;
            }
            match (cur, first_key) {
                (Expr::Ident(n), Some(Expr::Literal(Value::Str(f)))) if n == alias => {
                    if !out.contains(f) {
                        out.push(f.clone());
                    }
                }
                (Expr::Ident(n), Some(_)) if n == alias => return None, // dynamic key
                _ => {}
            }
            // Keys of the chain may themselves be expressions over the alias.
            let mut c: &Expr = expr;
            while let Expr::Member(o, k) = c {
                alias_fields(k, alias, out)?;
                c = o;
            }
            Some(())
        }
        Expr::Not(e) => alias_fields(e, alias, out),
        Expr::Binary(_, l, r) => {
            alias_fields(l, alias, out)?;
            alias_fields(r, alias, out)
        }
    }
}

/// `a AND b AND c` → `[a, b, c]`.
pub fn conjuncts(expr: &Expr) -> Vec<&Expr> {
    match expr {
        Expr::Binary(BinOp::And, l, r) => {
            let mut v = conjuncts(l);
            v.extend(conjuncts(r));
            v
        }
        e => vec![e],
    }
}

/// Resolve `alias.a.b[0]` by reference and clone only the final value. The
/// naive form cloned the whole row at `alias` for every member access, which
/// dominated WHERE / ON evaluation. `None` when the chain has a non-literal
/// key or ends in a computed key (`length`): those take the general path.
fn eval_path(expr: &Expr, scope: &Scope) -> Option<Result<Value, Error>> {
    let mut keys: Vec<&Value> = Vec::new();
    let mut cur = expr;
    while let Expr::Member(obj, key) = cur {
        let Expr::Literal(k) = key.as_ref() else { return None };
        keys.push(k);
        cur = obj;
    }
    let Expr::Ident(name) = cur else { return None };
    let Some(mut v) = scope.lookup(name) else {
        return Some(Err(Error::Eval(format!("unknown identifier '{name}'"))));
    };
    let last = keys.len().checked_sub(1)?;
    for (i, k) in keys.iter().rev().enumerate() {
        match v.get_ref(k) {
            Some(next) => v = next,
            // Missing key: Null, unless it is the last key and computed.
            None if i == last => return Some(Ok(v.get(k))),
            None => return Some(Ok(Value::Null)),
        }
    }
    Some(Ok(v.clone()))
}

pub fn eval(expr: &Expr, scope: &Scope) -> Result<Value, Error> {
    if matches!(expr, Expr::Member(..))
        && let Some(r) = eval_path(expr, scope)
    {
        return r;
    }
    Ok(match expr {
        Expr::Literal(v) => v.clone(),
        Expr::Ident(name) => match scope.lookup(name) {
            Some(v) => v.clone(),
            None => return Err(Error::Eval(format!("unknown identifier '{name}'"))),
        },
        Expr::Member(obj, key) => eval(obj, scope)?.get(&eval(key, scope)?),
        Expr::Not(e) => Value::Bool(!eval(e, scope)?.truthy()),
        Expr::Binary(BinOp::And, l, r) => {
            Value::Bool(eval(l, scope)?.truthy() && eval(r, scope)?.truthy())
        }
        Expr::Binary(BinOp::Or, l, r) => {
            Value::Bool(eval(l, scope)?.truthy() || eval(r, scope)?.truthy())
        }
        Expr::Binary(op, l, r) => {
            let (l, r) = (eval(l, scope)?, eval(r, scope)?);
            Value::Bool(match op {
                BinOp::Eq => l == r,
                BinOp::Ne => l != r,
                BinOp::Lt => l.compare(&r) == Some(Ordering::Less),
                BinOp::Gt => l.compare(&r) == Some(Ordering::Greater),
                BinOp::Le => matches!(l.compare(&r), Some(Ordering::Less | Ordering::Equal)),
                BinOp::Ge => matches!(l.compare(&r), Some(Ordering::Greater | Ordering::Equal)),
                BinOp::Like => match (&l, &r) {
                    (Value::Str(s), Value::Str(p)) => like(s, p),
                    _ => false,
                },
                BinOp::And | BinOp::Or => unreachable!(),
                BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div => return Ok(arith(*op, &l, &r)),
            })
        }
    })
}

/// Numbers only (`+` also joins two strings); anything else, or `/ 0`, is NULL.
fn arith(op: BinOp, l: &Value, r: &Value) -> Value {
    match (l, r) {
        (Value::Num(a), Value::Num(b)) => match op {
            BinOp::Add => Value::Num(a + b),
            BinOp::Sub => Value::Num(a - b),
            BinOp::Mul => Value::Num(a * b),
            BinOp::Div if *b != 0.0 => Value::Num(a / b),
            _ => Value::Null,
        },
        (Value::Str(a), Value::Str(b)) if op == BinOp::Add => Value::Str(format!("{a}{b}")),
        _ => Value::Null,
    }
}

/// SQL LIKE: `%` = any run, `_` = one char. Iterative matcher, no regex.
fn like(s: &str, pattern: &str) -> bool {
    let s: Vec<char> = s.chars().collect();
    let p: Vec<char> = pattern.chars().collect();
    let (mut i, mut j) = (0, 0);
    let mut backtrack: Option<(usize, usize)> = None;
    while i < s.len() {
        if j < p.len() && (p[j] == '_' || p[j] == s[i]) {
            i += 1;
            j += 1;
        } else if j < p.len() && p[j] == '%' {
            backtrack = Some((j, i));
            j += 1;
        } else if let Some((bj, bi)) = backtrack {
            j = bj + 1;
            i = bi + 1;
            backtrack = Some((bj, bi + 1));
        } else {
            return false;
        }
    }
    p[j..].iter().all(|&c| c == '%')
}

#[cfg(test)]
mod tests {
    use super::like;

    #[test]
    fn like_patterns() {
        assert!(like("simple test", "%test"));
        assert!(like("simple test", "s_mple%"));
        assert!(!like("simple test", "test%"));
        assert!(like("", "%"));
    }
}
