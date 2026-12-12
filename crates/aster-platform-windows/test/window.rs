use super::*;

#[test]
fn capture_recognizes_shortcut_editing_keys() {
    assert!(matches!(capture_key("Insert"), Event::Key { key: Key::Insert, mods: Mods::NONE, pressed: true }));
    assert!(matches!(capture_key("Shift+Delete"), Event::Key { key: Key::Delete, mods: Mods { shift: true, .. }, pressed: true }));
}

#[test]
fn clipboard_html_offsets_delimit_utf8_document_and_fragment() {
    let fragment = "<pre>界🙂&amp;</pre>";
    let data = clipboard_html(fragment);
    let offset = |field: &str| data.lines().find_map(|line| line.strip_prefix(field)).unwrap().parse::<usize>().unwrap();
    assert!(data[offset("StartHTML:")..offset("EndHTML:")].starts_with("<html>"));
    assert_eq!(&data[offset("StartFragment:")..offset("EndFragment:")], fragment);
    assert_eq!(&data[offset("EndHTML:")..], "\0");
}

#[test]
fn tray_routes_show_open_and_quit_with_or_without_windows() {
    use crate::tray::{Action, Command};
    for (windows, show, close) in [(None, Action::Open, Action::Exit), (Some(17), Action::Show(17), Action::Close(17))] {
        assert_eq!(Command::Show.resolve(windows), show);
        assert_eq!(Command::Quit.resolve(windows), close);
        assert_eq!(Command::NewWindow.resolve(windows), Action::Open);
    }
}

#[test]
fn tray_prefers_last_focus_among_surviving_windows() {
    let (tx, _events) = mpsc::channel();
    let queue = HubQueue { hwnd: 0, tx, clipboard: crate::clipboard::Clipboard::start(SystemClipboard(0)).unwrap() };
    let mut nodes: Vec<Rc<Node<()>>> = (1..=3).map(|id| Rc::new(Node {
        window: Win32Window::new(id, HWND::default(), queue.clone(), Default::default(), WindowFrame::Custom), queue: RefCell::default(),
        ready: Cell::new(false), focused_at: Cell::new(None), shared: std::ptr::null(),
    })).collect();
    assert_eq!(recent_window(&nodes).unwrap().window.id, 3);
    let now = std::time::Instant::now();
    nodes[0].focused_at.set(Some(now));
    nodes[1].focused_at.set(Some(now + std::time::Duration::from_secs(1)));
    assert_eq!(recent_window(&nodes).unwrap().window.id, 2);
    nodes.remove(1);
    assert_eq!(recent_window(&nodes).unwrap().window.id, 1);
    nodes.clear();
    assert!(recent_window(&nodes).is_none());
}

#[test]
fn capture_can_hold_move_and_release_a_pane_drag() {
    assert_eq!(capture_batch("Down@10,15;Move@40,45;Up@80,85"), vec![
        Event::MouseMove { x: 10.0, y: 15.0 },
        Event::MouseDown { x: 10.0, y: 15.0, button: MouseButton::Left, clicks: 1 },
        Event::MouseMove { x: 40.0, y: 45.0 },
        Event::MouseUp { x: 80.0, y: 85.0, button: MouseButton::Left },
    ]);
}

#[test]
fn a_hidden_window_can_draw_its_first_frame() {
    let (tx, _) = mpsc::channel();
    let hwnd = unsafe { CreateWindowExW(Default::default(), windows::core::w!("STATIC"), windows::core::w!(""), WS_POPUP,
        0, 0, 10, 10, None, None, None, None) }.unwrap();
    let queue = HubQueue { hwnd: 0, tx, clipboard: crate::clipboard::Clipboard::start(SystemClipboard(0)).unwrap() };
    let window = Win32Window::new(1, hwnd, queue, Default::default(), WindowFrame::Custom);
    assert!(!window.is_visible());
    let drawable = window.can_draw();
    unsafe { DestroyWindow(hwnd).unwrap(); }
    assert!(drawable);
}


#[test]
fn chromeless_window_keeps_system_menu_and_taskbar_operations() {
    let style = frame_style(WindowFrame::None);
    assert!(style.contains(WS_POPUP | WS_THICKFRAME | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX));
    assert!(!style.contains(WS_CAPTION));
}

#[test]
fn dropping_unused_system_destroys_its_hub() {
    let system = Win32::new().unwrap();
    let hwnd = system.hub;
    drop(system);
    assert!(!unsafe { IsWindow(Some(hwnd)) }.as_bool());
}

#[test]
fn failed_wake_can_be_retried() {
    let wake = Win32Waker { hwnd: 0, pending: Arc::default() };
    wake.post(|| false);
    assert!(!wake.pending.load(Ordering::Acquire));
    wake.post(|| true);
    assert!(wake.pending.load(Ordering::Acquire));
    wake.post(|| panic!("duplicate wake"));
}

#[test]
fn extreme_saved_coordinates_keep_the_extent_on_screen() {
    let saved = saved_rect(Placement { x: i32::MAX, y: i32::MAX, width: 800, height: 600, maximized: false });
    let area = RECT { left: -1920, top: 0, right: 0, bottom: 1080 };
    let r = fit_rect(saved, area);
    assert_eq!((r.left, r.top, r.right, r.bottom), (-800, 480, 0, 1080));
    let huge = RECT { left: i32::MIN, top: i32::MIN, right: i32::MAX, bottom: i32::MAX };
    assert_eq!(fit_rect(huge, area), area);
}

#[test]
fn separate_surrogates_never_inject_nul_or_join_across_text() {
    let (tx, _) = mpsc::channel();
    let queue = HubQueue { hwnd: 0, tx, clipboard: crate::clipboard::Clipboard::start(SystemClipboard(0)).unwrap() };
    let w = Win32Window::new(1, HWND::default(), queue, Default::default(), WindowFrame::Custom);
    let text: String = [0xdc00, 0xd83d, 65, 0xde42, 0xd83d, 0xde42].into_iter().filter_map(|u| utf16_char(&w, u)).collect();
    assert_eq!(text, "A🙂");
}

#[test]
fn frame_wait_reserves_a_slot_for_messages() {
    let handles = [HANDLE::default(); 64];
    assert_eq!(wait_set(&handles[..63]).0.len(), 63);
    let (active, timeout) = wait_set(&handles);
    assert_eq!(active.len(), 63);
    assert!((1..=16).contains(&timeout));
}

#[test]
fn oversized_clipboard_blocks_are_rejected_before_copying() {
    assert!(clipboard_size(true, 64 << 20).is_ok());
    assert!(clipboard_size(true, (64 << 20) + 1).is_err());
    assert!(clipboard_size(false, aster_platform::MAX_CLIPBOARD_IMAGE + 1).is_err());
}
