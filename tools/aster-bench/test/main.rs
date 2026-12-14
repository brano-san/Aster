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
