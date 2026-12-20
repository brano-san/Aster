use crate::Stats;
use std::collections::BTreeMap;

pub const HEADER: &str = "aster-bench\t2";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method { BestMedian, Pooled, Count, Legacy }

impl Method {
    fn label(self) -> &'static str {
        match self {
            Self::BestMedian => "best-median",
            Self::Pooled => "pooled",
            Self::Count => "count",
            Self::Legacy => "unknown",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Record {
    pub stats: Stats,
    pub method: Method,
    pub passes: usize,
    pub input: usize,
}

impl Record {
    pub fn faster(self, other: Self) -> Self {
        if other.stats.median < self.stats.median { other } else { self }
    }

    pub fn sampling(&self) -> String {
        if self.method == Method::Legacy { return "unknown sampling".into(); }
        format!("{} n={} passes={} input_bytes={}", self.method.label(), self.stats.points, self.passes, self.input)
    }

    pub fn line(&self, name: &str) -> String {
        let s = self.stats;
        format!("{name}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n", self.method.label(), s.points, self.passes, self.input, s.median, s.min, s.p90, s.allocs, s.bytes)
    }
}

fn parse_row(row: &str, versioned: bool) -> Option<(&str, Record)> {
    let mut fields = row.split_ascii_whitespace();
    let name = fields.next()?;
    let (method, points, passes, input) = if versioned {
        let method = match fields.next()? {
            "best-median" => Method::BestMedian,
            "pooled" => Method::Pooled,
            "count" => Method::Count,
            _ => return None,
        };
        let points = fields.next()?.parse::<usize>().ok()?;
        let passes = fields.next()?.parse::<usize>().ok()?;
        let input = fields.next()?.parse::<usize>().ok()?;
        if points == 0 || passes == 0 { return None; }
        (method, points, passes, input)
    } else {
        (Method::Legacy, 0, 0, 0)
    };
    let mut number = || fields.next()?.parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0);
    let stats = Stats { points, median: number()?, min: number()?, p90: number()?, allocs: number()?, bytes: number()? };
    if fields.next().is_some() || stats.min > stats.median || stats.median > stats.p90
        || method != Method::Count && stats.min == 0.0
        || method == Method::Count && (stats.allocs != 0.0 || stats.bytes != 0.0)
        || points == 1 && stats.min != stats.p90
    {
        return None;
    }
    Some((name, Record { stats, method, passes, input }))
}

pub fn parse(input: &str) -> Result<BTreeMap<String, Record>, String> {
    let mut rows = BTreeMap::new();
    let versioned = input.lines().next() == Some(HEADER);
    for (i, row) in input.lines().enumerate().skip(usize::from(versioned)) {
        let (name, record) = parse_row(row, versioned).ok_or_else(|| format!("invalid benchmark record on line {}", i + 1))?;
        if rows.insert(name.to_owned(), record).is_some() { return Err(format!("duplicate benchmark {name}")); }
    }
    if rows.is_empty() { return Err("empty benchmark file".into()); }
    Ok(rows)
}

pub fn compare(old: Option<&Record>, new: &Record) -> String {
    let Some(old) = old else { return "  new".into() };
    let same = old.method == new.method && old.passes == new.passes && old.input == new.input && old.stats.points == new.stats.points;
    let conditions = if same { String::new() } else { format!("  [{} -> {}]", old.sampling(), new.sampling()) };
    let (a, b) = (old.stats, new.stats);
    if new.method == Method::Count || old.method == Method::Count {
        if old.method != new.method { return conditions; }
        return format!("  {:.4} -> {:.4}{conditions}", a.median, b.median);
    }
    let percent = 100.0 * (b.median / a.median - 1.0);
    let mark = if same && a.points > 1 && a.min <= b.p90 && b.min <= a.p90 { "~" } else { "" };
    format!("  {mark}{:.2} -> {:.2} ns ({percent:+.2}%)  {:.3} -> {:.3} allocs/op{conditions}", a.median, b.median, a.allocs, b.allocs)
}

#[cfg(test)]
#[path = "../test/report.rs"]
mod tests;
