use crate::Stats;
use std::collections::BTreeMap;

pub fn line(name: &str, stats: &Stats) -> String {
    format!("{name}\t{}\t{}\t{}\t{}\t{}\n", stats.median, stats.min, stats.p90, stats.allocs, stats.bytes)
}

pub fn parse(input: &str) -> Result<BTreeMap<String, Stats>, String> {
    let mut rows = BTreeMap::new();
    for (i, row) in input.lines().enumerate() {
        let invalid = || format!("invalid benchmark record on line {}", i + 1);
        let mut fields = row.split_ascii_whitespace();
        let name = fields.next().ok_or_else(invalid)?;
        let mut number = || fields.next().and_then(|s| s.parse::<f64>().ok()).filter(|v| v.is_finite() && *v >= 0.0).ok_or_else(invalid);
        let stats = Stats { median: number()?, min: number()?, p90: number()?, allocs: number()?, bytes: number()? };
        if fields.next().is_some() || stats.min == 0.0 || stats.min > stats.median || stats.median > stats.p90 {
            return Err(invalid());
        }
        if rows.insert(name.to_owned(), stats).is_some() { return Err(format!("duplicate benchmark {name}")); }
    }
    if rows.is_empty() { return Err("empty benchmark file".into()); }
    Ok(rows)
}

pub fn compare(old: Option<&Stats>, new: &Stats) -> String {
    let Some(old) = old else { return "  new".into() };
    let percent = 100.0 * (new.median / old.median - 1.0);
    let mark = if old.min <= new.p90 && new.min <= old.p90 { "~" } else { "" };
    format!("  {mark}{:.2} -> {:.2} ns ({percent:+.2}%)  {:.3} -> {:.3} allocs/op", old.median, new.median, old.allocs, new.allocs)
}

#[cfg(test)]
#[path = "../test/report.rs"]
mod tests;
