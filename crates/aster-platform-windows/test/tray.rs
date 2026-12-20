use super::*;

#[test]
fn withdrawing_a_balloon_allows_nested_notifications() {
    let tray = Tray::new(HWND::default(), HINSTANCE::default());
    tray.balloons.borrow_mut().insert(3, Balloon { window: 1, tab: Target::Program { pane: 2, ticket: 7 }, data: Default::default() });
    let mut called = false;
    tray.withdraw_with(7, |_| {
        called = true;
        assert!(tray.balloons.try_borrow_mut().is_ok());
    });
    assert!(called);
}

#[test]
fn shared_icon_is_never_destroyed() {
    let tray = Tray::new(HWND::default(), HINSTANCE::default());
    assert!(tray._icon.is_none());
    let icon = tray.data.hIcon;
    assert!(!icon.is_invalid());
    drop(tray);
    let copy = unsafe { Owned::new(CopyIcon(icon).unwrap()) };
    assert!(!copy.is_invalid());
}
