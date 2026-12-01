//! File metadata exposed to queries as `alias.meta.<field>`.

use std::collections::BTreeMap;
use std::fs::Metadata;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::node::Value;

/// Fields: `path` (relative to cwd), `size` (bytes), `created` / `modified`
/// (ISO-8601 UTC, comparable as strings), `mode` (octal, e.g. "644"),
/// `rights` (e.g. "rw-r--r--"). Unavailable values are `null`
/// (e.g. `created` on filesystems without birth time, `mode` on Windows).
pub fn file_meta(file: &Path, cwd: &Path, md: &Metadata) -> BTreeMap<String, Value> {
    let mut m = BTreeMap::new();
    let rel = file.strip_prefix(cwd).unwrap_or(file);
    m.insert("path".into(), Value::Str(rel.to_string_lossy().into_owned()));
    m.insert("size".into(), Value::Num(md.len() as f64));
    m.insert("created".into(), time(md.created().ok()));
    m.insert("modified".into(), time(md.modified().ok()));
    let (mode, rights) = permissions(md);
    m.insert("mode".into(), mode);
    m.insert("rights".into(), rights);
    m
}

#[cfg(unix)]
fn permissions(md: &Metadata) -> (Value, Value) {
    use std::os::unix::fs::PermissionsExt;
    let mode = md.permissions().mode() & 0o777;
    let rights: String = (0..9)
        .map(|i| {
            let bit = 0o400 >> i;
            if mode & bit == 0 { '-' } else { ['r', 'w', 'x'][i % 3] }
        })
        .collect();
    (Value::Str(format!("{mode:o}")), Value::Str(rights))
}

#[cfg(not(unix))]
fn permissions(_: &Metadata) -> (Value, Value) {
    (Value::Null, Value::Null)
}

fn time(t: Option<SystemTime>) -> Value {
    match t.and_then(|t| t.duration_since(UNIX_EPOCH).ok()) {
        Some(d) => Value::Str(iso8601(d.as_secs())),
        None => Value::Null,
    }
}

/// Seconds since epoch → `YYYY-MM-DDTHH:MM:SSZ` (Howard Hinnant's civil_from_days).
fn iso8601(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(mo <= 2);
    format!(
        "{y:04}-{mo:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

#[cfg(test)]
mod tests {
    use super::iso8601;

    #[test]
    fn iso_dates() {
        assert_eq!(iso8601(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso8601(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(iso8601(1_796_083_199), "2026-11-30T23:59:59Z");
    }
}
