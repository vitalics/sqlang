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

pub fn eval(expr: &Expr, scope: &Scope) -> Result<Value, Error> {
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
            })
        }
    })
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
