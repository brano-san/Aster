use super::*;

#[test]
fn output_wakes_only_the_owner_in_a_four_window_batch() {
    let mut calls = [0; 4];
    let targets = Targets::default();
    for _ in 0..1024 {
        assert!(targets.request(Some(2)));
        assert!(!targets.request(Some(2)));
        targets.take().dispatch(0..4, |i| *i as u64, |i| calls[i] += 1);
    }
    eprintln!("wake batches=1024 windows=4 woken={calls:?}");
    assert_eq!(calls, [0, 0, 1024, 0]);
}

#[test]
fn global_requests_dominate_and_new_signals_survive_dispatch() {
    let targets = Targets::default();
    let collect = |batch: Batch| {
        let mut result = Vec::new();
        batch.dispatch(1..=4, |i| *i, |i| result.push(i));
        result
    };
    for requests in [[None, Some(1)], [Some(2), None]] {
        assert!(targets.request(requests[0]));
        assert!(!targets.request(requests[1]));
        assert_eq!(collect(targets.take()), [1, 2, 3, 4]);
    }
    assert!(targets.request(Some(4)));
    for id in [2, 2, 77] { assert!(!targets.request(Some(id))); }
    let previous = targets.take();
    assert!(targets.request(Some(3)));
    assert_eq!(collect(previous), [2, 4]);
    assert_eq!(collect(targets.take()), [3]);
    assert!(collect(targets.take()).is_empty());
}
