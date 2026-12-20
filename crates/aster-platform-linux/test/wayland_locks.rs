use super::*;

#[test]
fn failed_observer_setup_stops_dispatch_immediately() {
    assert!(!initialize(false, || unreachable!()));
    let mut replies = [true, false].into_iter();
    assert!(!initialize(true, || replies.next().unwrap()));
    let mut count = 0;
    assert!(initialize(true, || { count += 1; true }));
    assert_eq!(count, 3);
}

#[test]
fn keyboard_context_owns_its_library_until_drop() {
    for _ in 0..2 {
        let Some(lib) = load_library("libxkbcommon.so.0") else { return };
        drop(Xkb::new(lib).unwrap());
    }
}
