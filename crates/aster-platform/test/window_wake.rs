use super::*;

#[test]
fn output_wakes_only_the_owner_in_a_four_window_batch() {
    let mut calls = [0; 4];
    let targets = Targets::default();
    for _ in 0..1024 {
        assert!(targets.request(Some(2)));
        assert!(!targets.request(Some(2)));
        targets.take().dispatch_with(0..4, |i| *i as u64, |i, _| calls[i] += 1);
    }
    eprintln!("wake batches=1024 windows=4 woken={calls:?}");
    assert_eq!(calls, [0, 0, 1024, 0]);
}

#[test]
fn global_requests_dominate_and_new_signals_survive_dispatch() {
    let targets = Targets::default();
    let collect = |batch: Pending| {
        let mut result = Vec::new();
        batch.dispatch_with(1..=4, |i| *i, |i, _| result.push(i));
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

#[test]
fn batches_preserve_order_and_coalesce_repeats() {
    for count in [1u64, 4, 64] {
        let targets = Targets::default();
        for id in (1..=count).rev() {
            assert_eq!(targets.request(Some(id)), id == count);
            assert!(!targets.request(Some(id)));
        }
        let batch = targets.take();
        let heap = 0;
        assert!(matches!(batch.normal, Batch::One(_) | Batch::Nearby { .. }));
        eprintln!("targets={count} inline_bytes={} heap_bytes={heap}", size_of::<Pending>());
        let mut woke = Vec::new();
        batch.dispatch_with(0..=65, |id| *id, |id, _| woke.push(id));
        assert_eq!(woke, (1..=count).collect::<Vec<_>>());
    }
    let targets = Targets::default();
    for id in [4, 5, 3, 66, 2, 1, 200, u64::MAX, 1] { targets.request(Some(id)); }
    let mut woke = Vec::new();
    targets.take().dispatch_with([66, 1, 3, 5, 2, 71, 4, 200, u64::MAX], |id| *id, |id, _| woke.push(id));
    assert_eq!(woke, [66, 1, 3, 5, 2, 4, 200, u64::MAX]);
}

#[test]
fn full_window_wake_dominates_effects_and_closed_targets_disappear() {
    let targets = Targets::default();
    assert!(targets.effects(9));
    assert!(!targets.effects(3));
    assert!(!targets.effects(4));
    assert!(!targets.request(Some(4)));
    let mut calls = Vec::new();
    targets.take().dispatch_with(1..=4, |i| *i, |node, full| calls.push((node, full)));
    assert_eq!(calls, [(3, false), (4, true)]);
    assert!(targets.effects(1));
    assert!(!targets.request(None));
    targets.take().dispatch_with(1..=4, |i| *i, |_, full| assert!(full));
}
