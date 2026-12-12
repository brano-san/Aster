use super::*;

#[test]
fn failed_observer_setup_stops_dispatch_immediately() {
    assert!(!initialize(-1, || unreachable!()));
    let mut replies = [0, -1].into_iter();
    assert!(!initialize(0, || replies.next().unwrap()));
    assert!(initialize(0, || 0));
}
