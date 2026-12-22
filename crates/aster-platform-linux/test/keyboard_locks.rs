use super::*;
use crate::prerequisite::prerequisite;

#[test]
fn first_key_uses_existing_locks_and_focus_can_replace_both() {
    let (requests, _) = mpsc::sync_channel(1);
    let state = KeyboardLocks { requests, observed: Arc::new(AtomicU8::new(192)) };
    assert_eq!(state.take(0), 192);
    assert_eq!(state.take(128), 128);
    state.observed.store(0, Ordering::Release);
    assert_eq!(state.take(128), 0);
}

#[test]
fn unavailable_libraries_and_symbols_are_rejected() {
    assert!(load_library("/dev/null/aster").is_none());
    for _ in 0..2 {
        let Some(lib) = prerequisite(load_library("libxkbcommon.so.0"), "libxkbcommon.so.0") else { return };
        assert!(unsafe { lib.get::<unsafe extern "C" fn()>("aster_missing_symbol") }.is_err());
    }
}
