use super::*;
use std::cell::Cell;
use std::sync::mpsc;

#[test]
fn hub_recovers_failed_post_and_reentrant_enqueue() {
    let delivery = Delivery::default();
    let (tx, rx) = mpsc::channel();
    let signals = Cell::new(0);
    let fallback = Cell::new(0);
    let post = |id| {
        tx.send(id).unwrap();
        delivery.post(|| { signals.set(signals.get()+1); signals.get() > 1 }, || fallback.set(fallback.get()+1));
    };
    post(1);
    post(2);
    let mut seen = Vec::new();
    delivery.drain(|| {
        let n = rx.try_recv().unwrap();
        if n == 1 { post(3); }
        seen.push(n);
    }, || panic!());
    println!("posts={} fallback={} delivered={}", signals.get(), fallback.get(), seen.len());
    assert_eq!(seen, [1,2,3]);
    assert_eq!((signals.get(), fallback.get()), (1,1));
}

#[test]
fn hub_post_failure_drains_bounded_batches() {
    let delivery = Delivery::default();
    let fallback = Cell::new(false);
    for _ in 0..65 { delivery.post(|| false, || fallback.set(true)); }
    assert!(fallback.get());
    let mut received = 0;
    for expected in [32,64,65] {
        let mut more = false;
        delivery.drain(|| received += 1, || more = true);
        assert_eq!((received, more), (expected, expected < 65));
    }
    delivery.drain(|| panic!(), || panic!());
}
