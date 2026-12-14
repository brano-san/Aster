use super::*;

#[test]
fn median_and_nearest_rank_p90() {
    let stats = Stats::from_samples(&mut [3., 1., 10., 4., 9., 7., 2., 8., 6., 5.], 2.5, 10.0);
    assert_eq!(stats, Stats { median: 5.5, min: 1., p90: 9., allocs: 2.5, bytes: 10. });
    assert_eq!(Stats::from_samples(&mut [8., 4., 1.], 0., 0.).median, 4.);
    let one = Stats::from_samples(&mut [2.], 0., 0.);
    assert_eq!((one.min, one.median, one.p90), (2., 2., 2.));
}

#[test]
fn fastest_repeat_keeps_its_own_counters() {
    let a = Stats::from_samples(&mut [1., 30., 31.], 1., 100.);
    let b = Stats::from_samples(&mut [10., 20., 32.], 4., 200.);
    assert_eq!(a.faster(b), b);
    assert_eq!(b.faster(a), b);
}

#[test]
fn each_operation_gets_fresh_preparation() {
    let mut work = Work::prepared(Vec::new(), |v| v.push(42), |v| assert_eq!(v.pop(), Some(42)));
    (work.run)(5);
}
