mod runner;
mod profile;
mod flow;
mod vt;
mod core;
mod gfx;
mod proto;
mod zmodem;
mod ssh;
mod report;

use runner::{Bench, Scale, Stats};
use report::{Method, Record};
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "aster-bench [filter] [--samples N] [--repeat K] [--save FILE] [--compare FILE] [--list]";

struct Options {
    filter: String,
    samples: usize,
    repeat: usize,
    save: Option<PathBuf>,
    compare: Option<PathBuf>,
    list: bool,
}

fn options(mut args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut opts = Options { filter: String::new(), samples: 11, repeat: 1, save: None, compare: None, list: false };
    while let Some(arg) = args.next() {
        let mut value = || args.next().filter(|s| !s.starts_with("--") && !s.is_empty()).ok_or_else(|| format!("missing value for {arg}"));
        match arg.as_str() {
            "--list" => opts.list = true,
            "--save" => opts.save = Some(value()?.into()),
            "--compare" => opts.compare = Some(value()?.into()),
            "--samples" | "--repeat" => {
                let n = value()?.parse::<usize>().ok().filter(|n| (1..=1_000_000).contains(n))
                    .ok_or_else(|| format!("{arg} expects an integer from 1 to 1000000"))?;
                if arg == "--samples" { opts.samples = n; } else { opts.repeat = n; }
            }
            _ if !arg.starts_with('-') && opts.filter.is_empty() => opts.filter = arg,
            _ => return Err(format!("unexpected argument {arg}")),
        }
    }
    Ok(opts)
}

const ARCHIVE: &str = "vt/archive_feed";
const ARCHIVE_ALIAS: &str = "vt/review_archive";

fn benchmarks() -> Vec<Bench> {
    [vt::benchmarks(), core::benchmarks(), gfx::benchmarks(), proto::benchmarks(), zmodem::benchmarks(), ssh::benchmarks()].into_iter().flatten().filter(|b| b.name != ARCHIVE_ALIAS).collect()
}

fn select(filter: &str) -> Vec<Bench> {
    benchmarks().into_iter().filter(|b| b.name.contains(filter) || b.name == ARCHIVE && ARCHIVE_ALIAS.contains(filter)).collect()
}

fn baseline<'a>(old: &'a std::collections::BTreeMap<String, Record>, name: &str) -> Option<&'a Record> {
    old.get(name).or_else(|| if name == ARCHIVE { old.get(ARCHIVE_ALIAS) } else { None })
}

fn run(opts: Options) -> Result<(), String> {
    let selected = select(&opts.filter);
    let mut cases: Vec<_> = flow::cases().into_iter().filter(|(name, _)| name.contains(&opts.filter)).collect();
    if selected.is_empty() && cases.is_empty() { return Err(format!("no benchmarks match '{}'", opts.filter)); }
    if opts.list {
        for bench in selected { println!("{}", bench.name); }
        for (name, _) in cases { println!("{name}"); }
        return Ok(());
    }
    let old = opts.compare.as_ref().map(|path| {
        std::fs::read_to_string(path).map_err(|e| e.to_string()).and_then(|s| report::parse(&s))
            .map_err(|e| format!("{}: {e}", path.display()))
    }).transpose()?;
    let mut best: Vec<(String, Record)> = Vec::new();
    let mut profile = profile::Profile::new(Scale::FULL, opts.samples);
    for pass in 0..opts.repeat {
        if opts.repeat > 1 { eprintln!("Pass {}/{}", pass + 1, opts.repeat); }
        for (i, bench) in selected.iter().enumerate() {
            let mut work = (bench.setup)(Scale::FULL);
            let result = Record { stats: work.measure(opts.samples), method: Method::BestMedian, passes: opts.repeat, input: work.input_bytes };
            if pass == 0 {
                best.push((bench.name.to_owned(), result));
            } else {
                best[i].1 = best[i].1.faster(result);
            }
        }
        for &(name, run) in &cases { profile.run(name, run); }
        cases.reverse();
    }
    best.extend(profile.finish(opts.repeat));
    println!("{:<30} {:>14} {:>14} {:>14} {:>12} {:>15} {:>10}", "benchmark", "median ns", "min ns", "p90 ns", "allocs/op", "bytes/op", "MiB/s");
    let mut saved = format!("{}\n", report::HEADER);
    for (name, record) in best {
        let stats = record.stats;
        let size = record.input;
        let change = old.as_ref().map(|map| report::compare(baseline(map, &name), &record)).unwrap_or_default();
        saved.push_str(&record.line(&name));
        if record.method == Method::Count {
            println!("count {name} min={:.4} median={:.4} p90={:.4}  {}{change}", stats.min, stats.median, stats.p90, record.sampling());
            continue;
        }
        let speed = if size == 0 { "-".into() } else { format!("{:.2}", size as f64 * 1e9 / (1048576.0 * stats.median)) };
        println!("{name:<30} {:>14.2} {:>14.2} {:>14.2} {:>12.3} {:>15.2} {speed:>10}  {}{change}", stats.median, stats.min, stats.p90, stats.allocs, stats.bytes, record.sampling());
    }
    if let Some(path) = opts.save {
        std::fs::write(&path, saved).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
}

fn main() -> ExitCode {
    if std::env::args().skip(1).any(|s| matches!(s.as_str(), "-h" | "--help")) {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    match options(std::env::args().skip(1)).and_then(run) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => { eprintln!("{e}\n{USAGE}"); ExitCode::FAILURE }
    }
}

#[cfg(test)]
#[path = "../test/main.rs"]
mod tests;
