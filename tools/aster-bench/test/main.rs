use super::*;
use std::collections::BTreeSet;

#[test]
fn cli_accepts_filter_and_repeat_and_rejects_bad_counts() {
    let parse = |s: &str| options(s.split_whitespace().map(str::to_owned));
    let opts = parse("--repeat 3 vt/ --save a --samples 5 --compare b").unwrap();
    assert_eq!((opts.filter.as_str(), opts.samples, opts.repeat), ("vt/", 5, 3));
    assert_eq!(opts.save, Some(PathBuf::from("a")));
    assert_eq!(opts.compare, Some(PathBuf::from("b")));
    assert!(parse("--list").unwrap().list);
    for args in ["--samples 0", "--repeat -1", "--save", "--compare --list", "--other", "vt/ gfx/"] {
        assert!(parse(args).is_err(), "{args}");
    }
}

#[test]
fn smoke_every_benchmark_once() {
    let mut names = BTreeSet::new();
    for bench in benchmarks() {
        eprintln!("{}", bench.name);
        assert!(names.insert(bench.name));
        assert!(!bench.name.contains(char::is_whitespace));
        (bench.setup)(Scale::TINY).once();
    }
    for group in ["vt/", "core/", "gfx/", "proto/", "zmodem/", "ssh/"] {
        assert!(names.iter().any(|name| name.starts_with(group)), "{group}");
    }
}

#[test]
fn archive_alias_runs_once() {
    for filter in ["", "vt/", "vt/archive_feed", "vt/review_archive", "review_archive"] {
        let cases = select(filter);
        let count = cases.iter().filter(|b| matches!(b.name, "vt/archive_feed" | "vt/review_archive")).count();
        println!("filter={filter:?} archive_cases={count}");
        assert_eq!(count, 1);
        assert!(cases.iter().any(|b| b.name == ARCHIVE));
    }
    let mut old = report::parse("vt/review_archive 2 1 3 0 0").unwrap();
    assert_eq!(baseline(&old, ARCHIVE).unwrap().stats.median, 2.0);
    let mut primary = old[ARCHIVE_ALIAS];
    primary.stats.median = 1.0;
    old.insert(ARCHIVE.into(), primary);
    assert_eq!(baseline(&old, ARCHIVE).unwrap().stats.median, 1.0);
}
