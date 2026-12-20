use super::*;

const OLD: Record = Record {
    stats: Stats { points: 11, median: 10., min: 9., p90: 12., allocs: 2.25, bytes: 123.5 },
    method: Method::BestMedian, passes: 3, input: 4096,
};

#[test]
fn snapshot_round_trips_without_rounding() {
    let precise = Record { stats: Stats { median: 10.123456789, ..OLD.stats }, method: Method::Pooled, ..OLD };
    let text = format!("{HEADER}\n") + &OLD.line("vt/one") + &precise.line("core/two");
    assert!(text.starts_with("aster-bench\t2\nvt/one\tbest-median\t11\t3\t4096\t10\t9\t12\t2.25\t123.5\n"));
    let parsed = parse(&text).unwrap();
    assert_eq!(parsed["vt/one"], OLD);
    assert_eq!(parsed["core/two"], precise);
}

#[test]
fn rejects_broken_or_ambiguous_baselines() {
    for input in ["", "a 1 1 1 0", "a 1 1 1 0 0 1", "a NaN 1 2 3 4", "a 1 1 inf 0 0", "a 0 0 1 2 3", "a 9 2 4 0 0", "a 1 1 1 -2 0", "a 1 1 1 0 0\na 1 1 1 0 0"] {
        assert!(parse(input).is_err(), "{input}");
    }
}

#[test]
fn comparison_marks_overlapping_ranges_and_reports_both_counts() {
    let faster = Record { stats: Stats { points: 11, median: 7., min: 6., p90: 8., allocs: 1., bytes: 16. }, ..OLD };
    assert_eq!(compare(Some(&OLD), &faster), "  10.00 -> 7.00 ns (-30.00%)  2.250 -> 1.000 allocs/op");
    assert!(compare(Some(&faster), &OLD).contains("+42.86%"));
    let overlap = Record { stats: Stats { p90: OLD.stats.min, ..faster.stats }, ..faster };
    assert!(compare(Some(&OLD), &overlap).contains('~'));
    assert!(compare(Some(&overlap), &OLD).contains('~'));
    assert_eq!(compare(None, &OLD), "  new");
}

#[test]
fn legacy_and_single_sample_reports_do_not_imply_equal_sampling() {
    let legacy = parse("vt/one 10 9 12 2.25 123.5").unwrap()["vt/one"];
    let single = Record { stats: Stats::from_samples(&mut [10.], 0., 0.), method: Method::Pooled, passes: 1, input: 4096 };
    assert!(compare(Some(&legacy), &OLD).contains("unknown sampling"));
    assert!(!compare(Some(&single), &single).contains('~'));
    for previous in [legacy, single, Record { method: Method::Pooled, ..OLD }, Record { passes: 2, ..OLD }, Record { input: 8, ..OLD }] {
        let diff = compare(Some(&previous), &OLD);
        assert!(diff.contains(&previous.sampling()));
        assert!(diff.contains(&OLD.sampling()));
        assert!(!diff.contains('~'));
    }
}

#[test]
fn versioned_reports_check_counts_and_sampling_metadata() {
    let zero = Record { stats: Stats::from_samples(&mut [0.], 0., 0.), method: Method::Count, passes: 1, input: 0 };
    let saved = format!("{HEADER}\n{}", zero.line("flow/wakes"));
    assert_eq!(parse(&saved).unwrap()["flow/wakes"], zero);
    assert!(!compare(Some(&zero), &zero).contains("ns"));
    for row in ["a pooled 0 1 0 1 1 1 0 0", "a count 1 0 0 1 1 1 0 0", "a count 1 1 0 1 1 1 1 0",
        "a best-median 1 1 0 1 1 2 0 0", "a unknown 2 1 0 1 1 1 0 0", "a 1 1 1 0 0"] {
        assert!(parse(&format!("{HEADER}\n{row}")).is_err());
    }
}
