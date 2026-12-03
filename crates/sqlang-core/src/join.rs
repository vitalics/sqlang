//! `SELECT ... FROM ... [INNER | LEFT | RIGHT | FULL] JOIN ... ON ...`.
//!
//! Each side is scanned like a plain query (with WHERE parts pushed down when
//! that is safe), then sides are joined left to right in memory. An `ON` with
//! an equality between the new side and earlier sides uses a hash join;
//! anything else (`LIKE`, `<`) falls back to a nested loop.

use std::cmp::Ordering;
use std::collections::HashMap;

use crate::eval::{self, Scope, conjuncts, idents};
use crate::query::{BinOp, Dir, Expr, Join, JoinKind, Query};
use crate::{CodeNode, Error, Options, Output, Registry, Value};

static NULL: Value = Value::Null;

/// Joined rows: one node (or `None` for an unmatched OUTER side) per alias.
#[derive(Debug, Default)]
pub struct Joined {
    pub aliases: Vec<String>,
    pub tuples: Vec<Vec<Option<CodeNode>>>,
}

struct Side {
    rows: Vec<CodeNode>,
    values: Vec<Value>,
    files: usize,
}

/// A side is "preserved" when no OUTER join can bind it to NULL; only then may
/// a WHERE condition on it be applied before joining without changing results.
fn preserved(q: &Query, side: usize) -> bool {
    let nulls_later = |from: usize| q.joins[from..].iter().any(|j| matches!(j.kind, JoinKind::Right | JoinKind::Full));
    match side {
        0 => !nulls_later(0),
        s => !matches!(q.joins[s - 1].kind, JoinKind::Left | JoinKind::Full) && !nulls_later(s),
    }
}

fn and_all(parts: Vec<Expr>) -> Option<Expr> {
    parts.into_iter().reduce(|a, b| Expr::Binary(BinOp::And, Box::new(a), Box::new(b)))
}

fn side_reads_text(q: &Query, alias: &str) -> bool {
    let exprs = q
        .filter
        .iter()
        .chain(q.joins.iter().map(|j| &j.on))
        .chain(q.order_by.iter().map(|(e, _)| e));
    exprs.into_iter().any(|e| crate::needs_text(e, alias, false))
}

/// What to scan for one side of the join.
struct SideSpec<'a> {
    index: usize,
    entity: &'a str,
    alias: &'a str,
    from: &'a [String],
}

/// WHERE conjuncts that read only `alias`, applied while scanning that side;
/// `None` when the side can be NULL-extended (pushing down would change results).
pub(crate) fn pushed_filter(q: &Query, side: usize, alias: &str) -> Option<Expr> {
    if !preserved(q, side) {
        return None;
    }
    let parts = q.filter.as_ref().map(conjuncts).unwrap_or_default();
    and_all(
        parts
            .into_iter()
            .filter(|c| {
                let mut ids = Vec::new();
                idents(c, &mut ids);
                !ids.is_empty() && ids.iter().all(|i| i == alias)
            })
            .cloned()
            .collect(),
    )
}

fn scan_side(
    q: &Query,
    spec: SideSpec,
    registry: &Registry,
    opts: &Options,
    warnings: &mut Vec<String>,
) -> Result<Side, Error> {
    let SideSpec { index: side, entity, alias, from } = spec;
    let pushed = pushed_filter(q, side, alias);
    let side_q = Query {
        entity: entity.to_owned(),
        alias: alias.to_owned(),
        fields: None,
        from: from.to_vec(),
        joins: Vec::new(),
        filter: pushed,
        order_by: None,
        limit: None,
        group: None,
    };
    // Most side rows never reach the output: skip slicing their text unless an
    // expression of the query reads `<alias>.text`.
    let mut side_opts = *opts;
    side_opts.lazy_text = !side_reads_text(q, alias);
    let out = crate::run(&side_q, registry, &side_opts)?;
    for w in out.warnings {
        if !warnings.contains(&w) {
            warnings.push(w);
        }
    }
    // Values only carry the fields the query's expressions read for this side.
    let mut fields = Vec::new();
    let exprs = q.filter.iter().chain(q.joins.iter().map(|j| &j.on)).chain(q.order_by.iter().map(|(e, _)| e));
    let narrow = exprs.into_iter().all(|e| crate::eval::alias_fields(e, alias, &mut fields).is_some());
    let values = if narrow {
        out.rows.iter().map(|r| r.to_value_fields(&fields)).collect()
    } else {
        out.rows.iter().map(CodeNode::to_value).collect()
    };
    Ok(Side { rows: out.rows, values, files: out.files_searched })
}

/// `l = r` where one side reads only earlier aliases and the other only the
/// new one. Returns (expr over earlier sides, expr over the new side).
pub(crate) fn hash_key<'e>(on: &'e Expr, prev: &[String], new: &str) -> Option<(&'e Expr, &'e Expr)> {
    let reads = |e: &Expr| {
        let mut v = Vec::new();
        idents(e, &mut v);
        v
    };
    conjuncts(on).into_iter().find_map(|c| {
        let Expr::Binary(BinOp::Eq, l, r) = c else { return None };
        let (li, ri) = (reads(l), reads(r));
        let only_prev = |ids: &[String]| !ids.is_empty() && ids.iter().all(|i| prev.contains(i));
        let only_new = |ids: &[String]| ids.len() == 1 && ids[0] == new;
        if only_prev(&li) && only_new(&ri) {
            Some((l.as_ref(), r.as_ref()))
        } else if only_new(&li) && only_prev(&ri) {
            Some((r.as_ref(), l.as_ref()))
        } else {
            None
        }
    })
}

fn key(v: &Value) -> String {
    serde_json::to_string(v).unwrap_or_default()
}

type Tuple = Vec<Option<usize>>;

fn bindings<'a>(aliases: &'a [String], sides: &'a [Side], t: &[Option<usize>]) -> Vec<(&'a str, &'a Value)> {
    t.iter()
        .enumerate()
        .map(|(s, idx)| (aliases[s].as_str(), idx.map_or(&NULL, |i| &sides[s].values[i])))
        .collect()
}

fn join_step(
    tuples: Vec<Tuple>,
    join: &Join,
    aliases: &[String],
    sides: &[Side],
) -> Result<Vec<Tuple>, Error> {
    let new = sides.len() - 1;
    let right = &sides[new];
    let prev = &aliases[..new];
    let mut matched_right = vec![false; right.rows.len()];
    let mut out = Vec::new();

    // Hash join index over the new side, when ON has a usable equality.
    let hashed = match hash_key(&join.on, prev, &join.alias) {
        Some((left_expr, right_expr)) => {
            let mut index: HashMap<String, Vec<usize>> = HashMap::new();
            for (i, v) in right.values.iter().enumerate() {
                let k = eval::eval(right_expr, &Scope { bindings: &[(join.alias.as_str(), v)] })?;
                index.entry(key(&k)).or_default().push(i);
            }
            Some((left_expr, index))
        }
        None => None,
    };
    let all: Vec<usize> = (0..right.rows.len()).collect();
    // ON that is exactly the hash equality: a hash match is already a match.
    let on_is_key = hashed.is_some() && conjuncts(&join.on).len() == 1;

    for t in tuples {
        let candidates: &[usize] = match &hashed {
            Some((left_expr, index)) => {
                let b = bindings(aliases, sides, &t);
                let k = eval::eval(left_expr, &Scope { bindings: &b })?;
                index.get(&key(&k)).map_or(&[], Vec::as_slice)
            }
            None => &all,
        };
        let mut any = false;
        for &r in candidates {
            let mut cand = t.clone();
            cand.push(Some(r));
            if on_is_key || {
                let b = bindings(aliases, sides, &cand);
                eval::eval(&join.on, &Scope { bindings: &b })?.truthy()
            } {
                any = true;
                matched_right[r] = true;
                out.push(cand);
            }
        }
        if !any && matches!(join.kind, JoinKind::Left | JoinKind::Full) {
            let mut cand = t;
            cand.push(None);
            out.push(cand);
        }
    }
    if matches!(join.kind, JoinKind::Right | JoinKind::Full) {
        for (r, m) in matched_right.iter().enumerate() {
            if !m {
                let mut cand = vec![None; new];
                cand.push(Some(r));
                out.push(cand);
            }
        }
    }
    Ok(out)
}

pub(crate) fn run_join(q: &Query, registry: &Registry, opts: &Options) -> Result<Output, Error> {
    // Every side lists files from the same memo: one walk per base directory.
    let memo = crate::WalkMemo::default();
    let mut shared = *opts;
    if shared.walked.is_none() {
        shared.walked = Some(&memo);
    }
    let opts = &shared;
    let mut aliases = vec![q.alias.clone()];
    aliases.extend(q.joins.iter().map(|j| j.alias.clone()));
    let mut warnings = Vec::new();

    let main = SideSpec { index: 0, entity: &q.entity, alias: &q.alias, from: &q.from };
    let mut sides = vec![scan_side(q, main, registry, opts, &mut warnings)?];
    let main_files = sides[0].files;
    let mut tuples: Vec<Tuple> = (0..sides[0].rows.len()).map(|i| vec![Some(i)]).collect();
    for (k, join) in q.joins.iter().enumerate() {
        let from = join.from.as_deref().unwrap_or(&q.from);
        let spec = SideSpec { index: k + 1, entity: &join.entity, alias: &join.alias, from };
        sides.push(scan_side(q, spec, registry, opts, &mut warnings)?);
        let t0 = std::time::Instant::now();
        let before = tuples.len();
        tuples = join_step(tuples, join, &aliases[..=k + 1], &sides)?;
        if let Some(st) = opts.stats {
            let how = if hash_key(&join.on, &aliases[..=k], &join.alias).is_some() { "hash" } else { "nested loop" };
            st.note(format!(
                "join {}: {how}, {before} × {} rows → {} rows, {:.1} ms",
                join.alias,
                sides[k + 1].rows.len(),
                tuples.len(),
                t0.elapsed().as_secs_f64() * 1000.0
            ));
        }
    }

    if let Some(filter) = &q.filter {
        let mut kept = Vec::with_capacity(tuples.len());
        for t in tuples {
            if eval::eval(filter, &Scope { bindings: &bindings(&aliases, &sides, &t) })?.truthy() {
                kept.push(t);
            }
        }
        tuples = kept;
    }
    if let Some((expr, dir)) = &q.order_by {
        let mut keyed = tuples
            .into_iter()
            .map(|t| Ok((eval::eval(expr, &Scope { bindings: &bindings(&aliases, &sides, &t) })?, t)))
            .collect::<Result<Vec<_>, Error>>()?;
        keyed.sort_by(|(a, _), (b, _)| {
            let o = a.compare(b).unwrap_or(Ordering::Equal);
            if *dir == Dir::Desc { o.reverse() } else { o }
        });
        tuples = keyed.into_iter().map(|(_, t)| t).collect();
    }
    if let Some(l) = q.limit {
        tuples.truncate(l);
    }

    let mut tuples: Vec<Vec<Option<CodeNode>>> = tuples
        .into_iter()
        .map(|t| t.iter().enumerate().map(|(s, i)| i.map(|i| sides[s].rows[i].clone())).collect())
        .collect();
    // Only the rows that made it into the result get their source text.
    crate::fill_texts(tuples.iter_mut().flatten().flatten());
    Ok(Output {
        rows: Vec::new(),
        warnings,
        fields: q.fields.clone(),
        joined: Some(Joined { aliases, tuples }),
        files_searched: main_files,
        coverage: None,
        grouped: None,
    })
}
