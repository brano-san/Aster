use super::*;
use std::time::Duration;

#[test]
fn stages_sum_before_normalization_and_keep_all_repeats() {
    let mut profile = Profile::new(Scale::TINY, 1);
    for ns in [10, 4, 8] {
        let a = Batch { elapsed: Duration::from_nanos(ns), allocs: 2, bytes: 48 };
        profile.stages("frame", [("feed", a), ("draw", a)], 2, 1024);
    }
    let rows = profile.finish(3);
    assert_eq!(rows.len(), 3);
    let (_, Record { stats, input: size, .. }) = &rows[0];
    assert_eq!((stats.points, rows[0].1.method, rows[0].1.passes), (3, Method::Pooled, 3));
    assert_eq!((*size, stats.min, stats.median, stats.p90, stats.allocs, stats.bytes), (1024, 4., 8., 10., 2., 48.));
    assert_eq!(rows[1].1.stats.median, 4.);
}

#[test]
fn headless_scenarios_emit_comparable_timings_and_separate_counts() {
    let mut profile = Profile::new(Scale::TINY, 1);
    for (name, run) in crate::flow::cases() {
        eprintln!("{name}");
        profile.run(name, run);
        assert!(profile.rows.keys().any(|key| key.starts_with(&format!("{name}/"))));
    }
    assert_eq!(profile.counts["flow/output_8k/frames_per_mib"], [128.]);
    assert_eq!(profile.counts["flow/output_64k/requests_per_mib"], [128.]);
    assert_eq!(profile.counts["flow/output_64k/frames_per_mib"], [16.]);
    assert_eq!(profile.rows["flow/output_64k/per_mib"].input, 1024 * 1024);
    assert!(profile.counts["flow/idle/frames_per_s"][0] > 0.);
    let mut saved = format!("{}\n", crate::report::HEADER);
    for (name, record) in profile.finish(1) {
        saved.push_str(&record.line(&name));
    }
    let rows = crate::report::parse(&saved).unwrap();
    let counter = rows["flow/output_64k/frames_per_mib"];
    assert_eq!((counter.method, counter.stats.median), (Method::Count, 16.));
    assert_eq!(rows["flow/output_64k/per_mib"].stats.points, 1);
}
