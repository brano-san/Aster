use super::*;

const OLD: Stats = Stats { median: 10., min: 9., p90: 12., allocs: 2.25, bytes: 123.5 };

#[test]
fn snapshot_round_trips_without_rounding() {
    let precise = Stats { median: 10.123456789, ..OLD };
    let text = line("vt/one", &OLD) + &line("core/two", &precise);
    assert!(text.starts_with("vt/one\t10\t9\t12\t2.25\t123.5\n"));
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
    let faster = Stats { median: 7., min: 6., p90: 8., allocs: 1., bytes: 16. };
    assert_eq!(compare(Some(&OLD), &faster), "  10.00 -> 7.00 ns (-30.00%)  2.250 -> 1.000 allocs/op");
    assert!(compare(Some(&faster), &OLD).contains("+42.86%"));
    let overlap = Stats { p90: OLD.min, ..faster };
    assert!(compare(Some(&OLD), &overlap).contains('~'));
    assert!(compare(Some(&overlap), &OLD).contains('~'));
    assert_eq!(compare(None, &OLD), "  new");
}
