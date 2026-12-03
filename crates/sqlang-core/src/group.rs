//! `GROUP BY` and aggregates (`count`, `min`, `max`, `sum`, `avg`).
//!
//! The query runs without fields / ORDER BY / LIMIT; its rows (or joined
//! tuples) are grouped by the GROUP BY values in first-seen order. HAVING and
//! ORDER BY see the group's first row under its alias plus every aggregate by
//! name, so `ORDER BY n DESC` and `HAVING count > 3` work.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};

use crate::eval::{self, Scope};
use crate::query::{AggFunc, Dir, Query};
use crate::{CodeNode, Error, Options, Output, Registry, Value};

/// One row's bindings: alias → value (`Null` for an unmatched OUTER side).
type Bindings = Vec<(String, Value)>;

struct Acc {
    count: usize,
    sum: f64,
    min: Option<Value>,
    max: Option<Value>,
}

impl Acc {
    fn new() -> Acc {
        Acc { count: 0, sum: 0.0, min: None, max: None }
    }

    fn add(&mut self, v: Option<&Value>) {
        match v {
            None => self.count += 1, // count(*)
            Some(Value::Null) => {}
            Some(v) => {
                self.count += 1;
                if let Value::Num(n) = v {
                    self.sum += n;
                }
                if self.min.as_ref().is_none_or(|m| v.compare(m) == Some(Ordering::Less)) {
                    self.min = Some(v.clone());
                }
                if self.max.as_ref().is_none_or(|m| v.compare(m) == Some(Ordering::Greater)) {
                    self.max = Some(v.clone());
                }
            }
        }
    }

    fn result(&self, f: AggFunc) -> Value {
        match f {
            AggFunc::Count => Value::Num(self.count as f64),
            AggFunc::Sum => Value::Num(self.sum),
            AggFunc::Avg if self.count > 0 => Value::Num(self.sum / self.count as f64),
            AggFunc::Avg => Value::Null,
            AggFunc::Min => self.min.clone().unwrap_or(Value::Null),
            AggFunc::Max => self.max.clone().unwrap_or(Value::Null),
        }
    }
}

fn scope_of(b: &Bindings) -> Vec<(&str, &Value)> {
    b.iter().map(|(a, v)| (a.as_str(), v)).collect()
}

fn insert_path(map: &mut BTreeMap<String, Value>, path: &[String], v: Value) {
    if path.len() == 1 {
        map.insert(path[0].clone(), v);
        return;
    }
    let child = map.entry(path[0].clone()).or_insert_with(|| Value::Map(BTreeMap::new()));
    if let Value::Map(m) = child {
        insert_path(m, &path[1..], v);
    }
}

pub(crate) fn run_grouped(q: &Query, registry: &Registry, opts: &Options) -> Result<Output, Error> {
    let g = q.group.as_ref().expect("grouped query");
    let base = Query { fields: None, order_by: None, limit: None, group: None, ..q.clone() };
    let out = crate::run(&base, registry, opts)?;

    // Rows as bindings, plain or joined.
    let rows: Vec<Bindings> = match &out.joined {
        Some(j) => j
            .tuples
            .iter()
            .map(|t| {
                j.aliases
                    .iter()
                    .zip(t)
                    .map(|(a, n)| (a.clone(), n.as_ref().map_or(Value::Null, CodeNode::to_value)))
                    .collect()
            })
            .collect(),
        None => out.rows.iter().map(|n| vec![(q.alias.clone(), n.to_value())]).collect(),
    };

    // Group in first-seen order.
    let mut order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, (Bindings, Vec<Value>, Vec<Acc>)> = HashMap::new();
    for b in rows {
        let sc = scope_of(&b);
        let scope = Scope { bindings: &sc };
        let keys = g.by.iter().map(|e| eval::eval(e, &scope)).collect::<Result<Vec<_>, _>>()?;
        let k = serde_json::to_string(&keys).unwrap_or_default();
        let args = g
            .aggregates
            .iter()
            .map(|a| a.arg.as_ref().map(|e| eval::eval(e, &scope)).transpose())
            .collect::<Result<Vec<_>, _>>()?;
        let entry = groups.entry(k.clone()).or_insert_with(|| {
            order.push(k);
            (b.clone(), keys, g.aggregates.iter().map(|_| Acc::new()).collect())
        });
        for (acc, v) in entry.2.iter_mut().zip(&args) {
            acc.add(v.as_ref());
        }
    }
    // Aggregates without GROUP BY over zero rows: one group (count = 0).
    if g.by.is_empty() && order.is_empty() {
        order.push(String::new());
        groups.insert(String::new(), (Vec::new(), Vec::new(), g.aggregates.iter().map(|_| Acc::new()).collect()));
    }

    // Field list: aggregates by name, other fields must be GROUP BY expressions.
    let by_text: Vec<String> = g.by.iter().map(|e| e.to_string()).collect();
    let join_aliases: Vec<&str> = q.joins.iter().map(|j| j.alias.as_str()).collect();
    let field_text = |f: &[String]| {
        if join_aliases.contains(&f[0].as_str()) { f.join(".") } else { format!("{}.{}", q.alias, f.join(".")) }
    };
    let fields: Vec<Vec<String>> = match &q.fields {
        Some(f) => f.clone(),
        None => by_text.iter().map(|t| vec![t.clone()]).collect(),
    };
    for f in &fields {
        let is_agg = f.len() == 1 && g.aggregates.iter().any(|a| a.name == f[0]);
        if !is_agg && q.fields.is_some() && !by_text.contains(&field_text(f)) {
            return Err(Error::Syntax(format!(
                "field '{}' is neither an aggregate nor in GROUP BY{}",
                f.join("."),
                if by_text.is_empty() { String::new() } else { format!(" ({})", by_text.join(", ")) }
            )));
        }
    }

    let mut result: Vec<(Value, Bindings)> = Vec::new();
    for k in &order {
        let (first, keys, accs) = &groups[k];
        let aggs: Vec<(String, Value)> = g.aggregates.iter().zip(accs).map(|(a, acc)| (a.name.clone(), acc.result(a.func))).collect();
        // Scope for HAVING / ORDER BY: first row + aggregates by name.
        let mut env = first.clone();
        env.extend(aggs.iter().cloned());
        let sc = scope_of(&env);
        let scope = Scope { bindings: &sc };
        if let Some(h) = &g.having
            && !eval::eval(h, &scope)?.truthy()
        {
            continue;
        }
        let mut row = BTreeMap::new();
        for f in &fields {
            let v = if let Some((_, v)) = aggs.iter().find(|(n, _)| f.len() == 1 && *n == f[0]) {
                v.clone()
            } else if q.fields.is_none() {
                keys[by_text.iter().position(|t| *t == f[0]).unwrap_or(0)].clone()
            } else {
                let root = if join_aliases.contains(&f[0].as_str()) { f[0].as_str() } else { q.alias.as_str() };
                let path: &[String] = if root == q.alias { f } else { &f[1..] };
                let base = scope.lookup(root).cloned().unwrap_or(Value::Null);
                path.iter().fold(base, |v, k| v.get(&Value::Str(k.clone())))
            };
            insert_path(&mut row, f, v);
        }
        result.push((Value::Map(row), env));
    }

    if let Some((e, dir)) = &q.order_by {
        let mut keyed = result
            .into_iter()
            .map(|(row, env)| {
                let sc = scope_of(&env);
                Ok((eval::eval(e, &Scope { bindings: &sc })?, row, env))
            })
            .collect::<Result<Vec<_>, Error>>()?;
        keyed.sort_by(|(a, ..), (b, ..)| {
            let o = a.compare(b).unwrap_or(Ordering::Equal);
            if *dir == Dir::Desc { o.reverse() } else { o }
        });
        result = keyed.into_iter().map(|(_, r, e)| (r, e)).collect();
    }
    if let Some(l) = q.limit {
        result.truncate(l);
    }
    Ok(Output {
        warnings: out.warnings,
        files_searched: out.files_searched,
        grouped: Some(result.into_iter().map(|(r, _)| r).collect()),
        ..Output::default()
    })
}
