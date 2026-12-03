//! `EXPLAIN [ANALYZE] SELECT ...`: what the engine will do with a query, and
//! (with ANALYZE) what it actually did. The plan is computed by the same
//! functions the engine uses, so it cannot drift from execution.

use std::fmt::{self, Write as _};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::Instant;

use crate::query::{BinOp, Dir, Expr, JoinKind, Query};
use crate::{Entity, Error, Options, Registry, Value};

/// Counters filled during a run when `Options::stats` is set. Atomic because
/// files are scanned in parallel.
#[derive(Debug, Default)]
pub struct ScanStats {
    pub files_walked: AtomicUsize,
    pub files_matched: AtomicUsize,
    pub files_with_backend: AtomicUsize,
    pub files_prefiltered: AtomicUsize,
    pub files_index_skipped: AtomicUsize,
    pub files_parsed: AtomicUsize,
    pub files_cached: AtomicUsize,
    pub files_warned: AtomicUsize,
    pub rows_extracted: AtomicUsize,
    pub rows_entity: AtomicUsize,
    pub rows_where: AtomicUsize,
    pub walk_ns: AtomicU64,
    pub scan_ns: AtomicU64,
    pub sort_ns: AtomicU64,
    pub early_stop: AtomicBool,
    notes: Mutex<Vec<String>>,
}

impl ScanStats {
    pub(crate) fn add(c: &AtomicUsize, n: usize) {
        c.fetch_add(n, Relaxed);
    }

    pub(crate) fn time(c: &AtomicU64, since: Instant) {
        c.fetch_add(since.elapsed().as_nanos() as u64, Relaxed);
    }

    pub(crate) fn note(&self, s: String) {
        self.notes.lock().unwrap().push(s);
    }
}

fn ms(ns: &AtomicU64) -> f64 {
    ns.load(Relaxed) as f64 / 1e6
}

fn n(c: &AtomicUsize) -> usize {
    c.load(Relaxed)
}

// ---------- expressions back to text ----------

impl fmt::Display for Expr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Expr::Literal(Value::Str(s)) => write!(f, "'{}'", s.replace('\'', "\\'")),
            Expr::Literal(Value::Null) => f.write_str("NULL"),
            Expr::Literal(Value::Bool(b)) => f.write_str(if *b { "TRUE" } else { "FALSE" }),
            Expr::Literal(v) => write!(f, "{}", serde_json::to_string(v).unwrap_or_default()),
            Expr::Ident(i) => f.write_str(i),
            Expr::Member(o, k) => match k.as_ref() {
                Expr::Literal(Value::Str(name)) if !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_') => {
                    write!(f, "{o}.{name}")
                }
                k => write!(f, "{o}[{k}]"),
            },
            Expr::Not(e) => write!(f, "NOT ({e})"),
            Expr::Binary(op @ (BinOp::Eq | BinOp::Ne), l, r) if matches!(r.as_ref(), Expr::Literal(Value::Null)) => {
                write!(f, "{l} IS {}NULL", if *op == BinOp::Ne { "NOT " } else { "" })
            }
            Expr::Binary(op, l, r) => {
                let op = match op {
                    BinOp::Or => "OR",
                    BinOp::And => "AND",
                    BinOp::Eq => "=",
                    BinOp::Ne => "!=",
                    BinOp::Like => "LIKE",
                    BinOp::Lt => "<",
                    BinOp::Gt => ">",
                    BinOp::Le => "<=",
                    BinOp::Ge => ">=",
                    BinOp::Add => "+",
                    BinOp::Sub => "-",
                    BinOp::Mul => "*",
                    BinOp::Div => "/",
                };
                let paren = |e: &Expr| matches!(e, Expr::Binary(BinOp::Or, ..)) && op == "AND";
                let side = |e: &Expr| if paren(e) { format!("({e})") } else { e.to_string() };
                write!(f, "{} {op} {}", side(l), side(r))
            }
        }
    }
}

// ---------- plan ----------

fn entity_line(name: &str, registry: &Registry) -> Result<String, Error> {
    Ok(match Entity::resolve(name, registry)? {
        Entity::Categories(c) => {
            let cats: Vec<_> = c.iter().map(|c| c.as_str()).collect();
            format!("{name} → categories [{}] in every language", cats.join(", "))
        }
        Entity::Kind(k) => {
            let langs: Vec<_> = registry.languages().filter(|l| l.kinds().iter().any(|d| d.name == k)).map(|l| l.id()).collect();
            format!("{name} → kind '{k}' (only {}; other files yield no rows)", langs.join(", "))
        }
    })
}

fn globs_line(from: &[String]) -> String {
    from.iter()
        .map(|p| if p.contains('/') { format!("'{p}' (path from cwd)") } else { format!("'{p}' (file name, any directory)") })
        .collect::<Vec<_>>()
        .join(", ")
}

fn prefilter_line(q: &Query, registry: &Registry) -> String {
    match q.filter.as_ref().and_then(|f| crate::name_needles(f, &q.alias)) {
        Some(names) => {
            let on: Vec<_> = registry.languages().filter(|l| l.names_in_source()).map(|l| l.id()).collect();
            format!(
                "name in [{}]: files without any of these are not parsed ({})",
                names.iter().map(|n| format!("'{n}'")).collect::<Vec<_>>().join(", "),
                on.join(", ")
            )
        }
        None => format!(
            "none: every matching file is parsed (add a top-level `{0}.name = '...'` or `{0}.name IN (...)` to WHERE to enable it)",
            q.alias
        ),
    }
}

fn plan(q: &Query, registry: &Registry, opts: &Options) -> Result<String, Error> {
    let mut s = String::new();
    let w = &mut s;
    writeln!(w, "SELECT {} AS {}", q.entity, q.alias).ok();
    writeln!(w, "  entity:    {}", entity_line(&q.entity, registry)?).ok();
    writeln!(w, "  from:      {} · .gitignore and hidden files skipped", globs_line(&q.from)).ok();
    let walk_from = |from: &[String]| {
        crate::walk::bases(from)
            .iter()
            .map(|b| if b.as_os_str().is_empty() { "./ (whole tree)".to_owned() } else { format!("{}/", b.display()) })
            .collect::<Vec<_>>()
            .join(", ")
    };
    writeln!(w, "  walk:      {} (parallel)", walk_from(&q.from)).ok();
    if q.joins.is_empty() {
        writeln!(w, "  prefilter: {}", prefilter_line(q, registry)).ok();
    }
    match &q.filter {
        Some(f) => writeln!(
            w,
            "  where:     {f}{}",
            if crate::needs_text(f, &q.alias, false) { "  (reads `text`: source sliced before filtering)" } else { "" }
        ),
        None => writeln!(w, "  where:     none"),
    }
    .ok();
    for (k, j) in q.joins.iter().enumerate() {
        let kind = match j.kind {
            JoinKind::Inner => "INNER",
            JoinKind::Left => "LEFT",
            JoinKind::Right => "RIGHT",
            JoinKind::Full => "FULL",
        };
        let from = j.from.as_deref().map_or_else(|| "same files as FROM".to_owned(), globs_line);
        writeln!(w, "  join:      {kind} JOIN {} AS {} IN {from}", j.entity, j.alias).ok();
        writeln!(w, "             entity {}", entity_line(&j.entity, registry)?).ok();
        let prev: Vec<String> = std::iter::once(q.alias.clone()).chain(q.joins[..k].iter().map(|x| x.alias.clone())).collect();
        let how = match crate::join::hash_key(&j.on, &prev, &j.alias) {
            Some((l, r)) => format!("hash join on {l} = {r}"),
            None => "nested loop: ON has no equality between the sides; every pair is compared".to_owned(),
        };
        writeln!(w, "             ON {} → {how}", j.on).ok();
    }
    if !q.joins.is_empty() {
        let aliases: Vec<&str> = std::iter::once(q.alias.as_str()).chain(q.joins.iter().map(|j| j.alias.as_str())).collect();
        for (i, a) in aliases.iter().enumerate() {
            let p = crate::join::pushed_filter(q, i, a);
            writeln!(
                w,
                "  pushdown:  {a}: {}",
                p.map_or_else(|| "none (no single-side condition, or this side can be NULL)".to_owned(), |e| e.to_string())
            )
            .ok();
        }
    }
    if let Some(g) = &q.group {
        let by: Vec<String> = g.by.iter().map(|e| e.to_string()).collect();
        let aggs: Vec<String> = g
            .aggregates
            .iter()
            .map(|a| format!("{}({}) AS {}", a.func.as_str(), a.arg.as_ref().map_or("*".to_owned(), |e| e.to_string()), a.name))
            .collect();
        writeln!(w, "  group by:  {}", if by.is_empty() { "(one group: aggregates over all rows)".to_owned() } else { by.join(", ") }).ok();
        if !aggs.is_empty() {
            writeln!(w, "  aggregate: {}", aggs.join(", ")).ok();
        }
        if let Some(h) = &g.having {
            writeln!(w, "  having:    {h}").ok();
        }
    }
    if let Some((e, d)) = &q.order_by {
        writeln!(w, "  order by:  {e} {}", if *d == Dir::Desc { "DESC" } else { "ASC" }).ok();
    }
    match (q.limit, &q.order_by, q.joins.is_empty() && q.group.is_none()) {
        (Some(l), None, true) => writeln!(w, "  limit:     {l}; scanning stops once {l} rows are found"),
        (Some(l), _, _) => writeln!(w, "  limit:     {l}; applied after all rows are collected (ORDER BY / JOIN / GROUP BY)"),
        (None, ..) => writeln!(w, "  limit:     none"),
    }
    .ok();
    let fields = q.fields.as_ref().map_or_else(
        || "default (all but meta, file)".to_owned(),
        |f| format!("({})", f.iter().map(|p| p.join(".")).collect::<Vec<_>>().join(", ")),
    );
    writeln!(w, "  fields:    {fields}").ok();
    writeln!(w, "  cache:     {}", if opts.cache.is_some() { "on" } else { "off" }).ok();
    let uses_index = q.joins.is_empty() && q.filter.as_ref().and_then(|f| crate::name_needles(f, &q.alias)).is_some();
    writeln!(
        w,
        "  index:     {}",
        match (opts.index, uses_index) {
            (None, _) => "off".to_owned(),
            (Some(ix), true) => format!("{} files indexed; unchanged files without the name are skipped unread", ix.len()),
            (Some(ix), false) => format!("{} files indexed, not used: no name / extra.method equality in WHERE", ix.len()),
        }
    )
    .ok();
    writeln!(
        w,
        "  symbols:   {}",
        opts.symbols.map_or_else(|| "off".to_owned(), |ix| format!("SCIP index, {} documents", ix.docs.len()))
    )
    .ok();
    Ok(s)
}

/// `EXPLAIN` (plan only) or `EXPLAIN ANALYZE` (plan, run, actual numbers).
pub fn explain(q: &Query, analyze: bool, registry: &Registry, opts: &Options) -> Result<String, Error> {
    let mut text = plan(q, registry, opts)?;
    if !analyze {
        return Ok(text);
    }
    let stats = ScanStats::default();
    let mut o = *opts;
    o.stats = Some(&stats);
    let t0 = Instant::now();
    let out = crate::run(q, registry, &o)?;
    let total = t0.elapsed().as_secs_f64() * 1000.0;
    let w = &mut text;
    let side_note = if q.joins.is_empty() { "" } else { " (all join sides together)" };
    writeln!(w, "actual{side_note}:").ok();
    writeln!(
        w,
        "  files:     {} walked → {} matched FROM → {} with a backend → {} skipped by index (not read), {} skipped by prefilter, {} parsed, {} from cache, {} unreadable / unparsable",
        n(&stats.files_walked),
        n(&stats.files_matched),
        n(&stats.files_with_backend),
        n(&stats.files_index_skipped),
        n(&stats.files_prefiltered),
        n(&stats.files_parsed),
        n(&stats.files_cached),
        n(&stats.files_warned)
    )
    .ok();
    writeln!(
        w,
        "  rows:      {} extracted → {} match the entity → {} pass WHERE → {} returned",
        n(&stats.rows_extracted),
        n(&stats.rows_entity),
        n(&stats.rows_where),
        out.len()
    )
    .ok();
    if stats.early_stop.load(Relaxed) {
        writeln!(w, "  early stop: LIMIT reached before all files were scanned").ok();
    }
    for note in stats.notes.lock().unwrap().iter() {
        writeln!(w, "  {note}").ok();
    }
    writeln!(
        w,
        "  time:      walk {:.1} ms · scan {:.1} ms (parallel) · sort {:.1} ms · total {total:.1} ms",
        ms(&stats.walk_ns),
        ms(&stats.scan_ns),
        ms(&stats.sort_ns)
    )
    .ok();
    if out.is_empty() {
        writeln!(w, "  hint:      0 rows; check the files / prefilter / where counts above to see where rows were lost").ok();
    }
    Ok(text)
}
