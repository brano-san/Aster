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
