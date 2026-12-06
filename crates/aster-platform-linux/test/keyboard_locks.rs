use super::*;

#[test]
fn first_key_uses_existing_locks_and_focus_can_replace_both() {
    let (requests, _) = mpsc::sync_channel(1);
    let state = KeyboardLocks { requests, observed: Arc::new(AtomicU8::new(192)) };
    assert_eq!(state.take(0), 192);
    assert_eq!(state.take(128), 128);
    state.observed.store(0, Ordering::Release);
    assert_eq!(state.take(128), 0);
}
