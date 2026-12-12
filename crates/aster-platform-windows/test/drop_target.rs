use super::*;

#[test]
fn unregistered_drop_event_is_ignored() {
    let window = HWND::default();
    assert!(take_event(window, LPARAM(42)).is_none());
    let mut stale = LPARAM::default();
    dispatch(window, Event::FileDragLeave, |key| stale = key);
    assert!(take_event(window, stale).is_none());
}

#[test]
fn nested_drop_events_belong_to_one_window_and_are_consumed_once() {
    let window = HWND::default();
    let other = HWND(std::ptr::dangling_mut());
    dispatch(window, Event::FileDragLeave, |outer| {
        dispatch(other, Event::FileDragLeave, |inner| {
            assert!(take_event(window, inner).is_none());
            assert!(take_event(other, outer).is_none());
            assert_eq!(take_event(other, inner), Some(Event::FileDragLeave));
            assert!(take_event(other, inner).is_none());
        });
        assert_eq!(take_event(window, outer), Some(Event::FileDragLeave));
    });
}

#[test]
fn excessive_or_inconsistent_drop_lists_are_rejected() {
    let calls = Cell::new(0);
    let paths = query_paths(|i, _| {
        calls.set(calls.get() + 1);
        if i == u32::MAX { 4097 } else { 1 }
    });
    assert!(paths.is_empty());
    assert_eq!(calls.get(), 1);
    assert!(query_paths(|i, buf| if i == u32::MAX { 1 } else if buf.is_none() { 2 } else { 1 }).is_empty());
    assert_eq!(query_paths(|_, buf| { if let Some(b) = buf { b[0] = 65; } 1 }), ["A"]);
}

#[test]
fn closing_the_ui_apartment_balances_ole_initialization() {
    std::thread::spawn(|| {
        use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
        drop(Apartment::enter().unwrap());
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
            CoUninitialize();
        }
    }).join().unwrap();
}
