use super::*;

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
    let queue = HubQueue { hwnd: 0, tx, delivery: Arc::default(), wake: WakeSignal::new().unwrap(), clipboard: crate::clipboard::Clipboard::start(SystemClipboard(0)).unwrap() };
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

pub(crate) fn with_test_window(id: WindowId, run: impl FnOnce(&Win32Window)) {
    struct Hidden(HWND);
    impl Drop for Hidden {
        fn drop(&mut self) { unsafe { DestroyWindow(self.0).unwrap(); } }
    }
    let (tx, _) = mpsc::channel();
    let hwnd = Hidden(unsafe { CreateWindowExW(Default::default(), windows::core::w!("STATIC"), windows::core::w!(""), WS_POPUP,
        0, 0, 32, 32, None, None, None, None) }.unwrap());
    let queue = HubQueue { hwnd: 0, tx, delivery: Arc::default(), wake: WakeSignal::new().unwrap(), clipboard: crate::clipboard::Clipboard::start(SystemClipboard(0)).unwrap() };
    let window = Win32Window::new(id, HWND::default(), queue, Default::default(), WindowFrame::Custom);
    window.hwnd.set(hwnd.0);
    unsafe { update_size(&window); }
    run(&window);
}

#[test]
fn a_hidden_window_can_draw_its_first_frame() {
    with_test_window(1, |window| {
        assert!(!window.is_visible());
        assert!(window.can_draw());
    });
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
    let wake = Win32Waker { hwnd: 0, signal: WakeSignal::new().unwrap() };
    wake.post(|| false);
    assert!(!wake.signal.pending.load(Ordering::Acquire));
    wake.post(|| true);
    assert!(wake.signal.pending.load(Ordering::Acquire));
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
    let queue = HubQueue { hwnd: 0, tx, delivery: Arc::default(), wake: WakeSignal::new().unwrap(), clipboard: crate::clipboard::Clipboard::start(SystemClipboard(0)).unwrap() };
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

#[test]
fn failed_post_delivers_a_coalesced_wake_without_a_third_sender() {
    let system = Win32::new().unwrap();
    let wake = system.waker();
    wake.post(|| {
        wake.post(|| panic!("duplicate wake"));
        false
    });
    let poll = || unsafe { WaitForSingleObjectEx(wake.signal.handle(), 0, false) };
    assert_eq!(poll(), WAIT_OBJECT_0);
    assert_eq!(poll(), WAIT_TIMEOUT);
    drop(system);
    wake.post(|| panic!("closed hub"));
    assert_eq!(poll(), WAIT_TIMEOUT);
}

#[test]
fn hidden_after_occlusion_disarms_probe() {
    let (tx, _) = mpsc::channel();
    let hwnd = unsafe { CreateWindowExW(Default::default(), windows::core::w!("STATIC"), windows::core::w!(""), WS_POPUP,
        0, 0, 10, 10, None, None, None, None) }.unwrap();
    let queue = HubQueue { hwnd: 0, tx, delivery: Arc::default(), wake: WakeSignal::new().unwrap(), clipboard: crate::clipboard::Clipboard::start(SystemClipboard(0)).unwrap() };
    let window = Win32Window::new(1, hwnd, queue, Default::default(), WindowFrame::Custom);
    window.hwnd.set(hwnd);
    assert!(window.can_draw());
    assert_ne!(unsafe { SetTimer(Some(hwnd), OCCLUSION_TIMER, 200, None) }, 0);
    window.set_visible(false);
    let drawable = (0..1000).filter(|_| window.can_draw()).count();
    let armed = unsafe { KillTimer(Some(hwnd), OCCLUSION_TIMER) }.is_ok();
    eprintln!("hidden checks=1000 drawable={drawable} armed={armed}");
    assert_eq!(drawable, 0);
    assert!(!armed);
    assert!(!window.redraw.get());
    unsafe { DestroyWindow(hwnd).unwrap(); }
}

#[test]
fn show_after_hide_requests_first_frame() {
    let (tx, _) = mpsc::channel();
    let queue = HubQueue { hwnd: 0, tx, delivery: Arc::default(), wake: WakeSignal::new().unwrap(), clipboard: crate::clipboard::Clipboard::start(SystemClipboard(0)).unwrap() };
    let window = Win32Window::new(1, HWND::default(), queue, Default::default(), WindowFrame::Custom);
    window.frame_visibility(false);
    assert!(!window.can_draw());
    window.frame_visibility(true);
    assert!(window.can_draw());
    assert!(window.redraw.get());
}

#[test]
fn checkpoint_deadline_preserves_earlier_frame_wake_and_rounds_up() {
    use std::time::{Duration, Instant};
    let now = Instant::now();
    assert_eq!(wait_timeout(u32::MAX, None, now), u32::MAX);
    assert_eq!(wait_timeout(16, Some(now + Duration::from_millis(40)), now), 16);
    assert_eq!(wait_timeout(u32::MAX, Some(now + Duration::from_micros(1100)), now), 2);
    assert_eq!(wait_timeout(u32::MAX, Some(now), now), 0);
}

#[test]
fn window_snapshots_survive_nested_removal_and_frame_lists_reuse_storage() {
    let (tx, _events) = mpsc::channel();
    let queue = HubQueue { hwnd: 0, tx, delivery: Arc::default(), wake: WakeSignal::new().unwrap(), clipboard: crate::clipboard::Clipboard::start(SystemClipboard(0)).unwrap() };
    let nodes: Vec<Rc<Node<()>>> = (1..=8).map(|id| Rc::new(Node {
        window: Win32Window::new(id, HWND::default(), queue.clone(), Default::default(), WindowFrame::Custom), queue: RefCell::default(),
        ready: Cell::new(false), focused_at: Cell::new(None), shared: std::ptr::null(),
    })).collect();
    let windows = RefCell::new(Rc::new(nodes));
    let snapshot = windows.borrow().clone();
    assert!(Rc::ptr_eq(&snapshot, &windows.borrow()));
    for n in snapshot.iter() { n.window.sync.waitable.set(HANDLE(1 as _)); }
    let mut frames = FrameWait::default();
    let wake = HANDLE(2 as _);
    frames.prepare(&snapshot, wake);
    assert_eq!(frames.handles.len(), 9);
    assert_eq!(frames.handles[0], wake);
    let buffers = (frames.dirty.as_ptr(), frames.paced.as_ptr(), frames.handles.as_ptr());
    for (index, node) in snapshot.iter().enumerate() {
        if index == 0 { Rc::make_mut(&mut windows.borrow_mut()).remove(1); }
        assert_eq!(node.window.id, index as u64 + 1);
    }
    let remaining = windows.borrow().clone();
    assert!(!Rc::ptr_eq(&snapshot, &remaining));
    assert_eq!(remaining.len(), 7);
    assert_eq!(remaining[1].window.id, 3);
    remaining[0].window.redraw.set(false);
    remaining[1].window.sync.waitable.set(HANDLE::default());
    frames.prepare(&remaining, wake);
    assert_eq!(frames.dirty, [1, 2, 3, 4, 5, 6]);
    assert_eq!(frames.paced, [2, 3, 4, 5, 6]);
    assert_eq!(frames.handles.len(), 6);
    frames.prepare::<()>(&[], wake);
    assert!(frames.dirty.is_empty() && frames.paced.is_empty() && frames.handles.is_empty());
    assert_eq!(buffers, (frames.dirty.as_ptr(), frames.paced.as_ptr(), frames.handles.as_ptr()));
    frames.prepare(&snapshot, wake);
    assert_eq!(frames.dirty.len(), 7);
    assert_eq!(frames.handles.len(), 7);
    assert_eq!(buffers, (frames.dirty.as_ptr(), frames.paced.as_ptr(), frames.handles.as_ptr()));
}

fn window_loop() -> std::sync::MutexGuard<'static, ()> {
    static LOOP: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOOP.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[test]
fn continuous_wakes_allow_frames_and_deadlines_before_the_queue_empties() {
    struct Burst {
        wake: Win32Waker,
        remaining: usize,
        frames: Rc<Cell<usize>>,
        checks: Rc<Cell<usize>>,
    }
    impl WindowHandler<Win32> for Burst {
        fn created(&mut self, _: &Win32Window, _: bool) -> aster_core::config::StartState {
            self.wake.wake();
            aster_core::config::StartState::Normal
        }
        fn event(&mut self, _: &Win32Window, _: Event) {}
        fn hit_test(&mut self, _: &Win32Window, _: f32, _: f32) -> HitArea { HitArea::Client }
        fn woken(&mut self, window: &Win32Window) {
            self.remaining -= 1;
            window.request_redraw();
            if self.remaining == 0 { window.close(); } else { self.wake.wake(); }
        }
        fn before_wait(&mut self, _: std::time::Instant) -> Option<std::time::Instant> {
            if self.remaining > 0 { self.checks.set(self.checks.get() + 1); }
            None
        }
        fn redraw(&mut self, _: &Win32Window) {
            if (1..1024).contains(&self.remaining) && self.checks.get() > 0 {
                self.frames.set(self.frames.get() + 1);
            }
        }
        fn destroyed(&mut self, _: &Win32Window) {}
    }
    let _alone = window_loop();
    for _ in 0..2 {
        let frames = Rc::new(Cell::new(0));
        let checks = Rc::new(Cell::new(0));
        let system = Win32::new().unwrap();
        let handler = Burst { wake: system.waker(), remaining: 1024, frames: frames.clone(), checks: checks.clone() };
        system.run(WindowOptions { title: String::new(), frame: WindowFrame::Custom, placement: None, dark: false, visible: false }, handler).unwrap();
        eprintln!("frames_before_empty={} deadline_checks={}", frames.get(), checks.get());
        assert!(frames.get() >= 15 && checks.get() >= 15);
        assert!(HUB.get().is_none() && CREATING.get().is_none());
        assert!(WINDOWS.with_borrow(|windows| windows.is_empty()));
    }
}

#[test]
fn message_index_never_marks_truncated_frame_ready() {
    for count in 62..=64 {
        let handles = vec![HANDLE::default(); count + 1];
        let active = wait_set(&handles).0.len();
        for index in 0..count {
            for result in [0, active, 258] { assert!(!frame_signaled(index, result, active)); }
            assert_eq!(frame_signaled(index, active - 1, active), index == active - 2);
        }
    }
}

#[test]
fn clipboard_roundtrip_size() {
    let pair = [0xd83d, 0xde00, 0, 0x41];
    assert_eq!(decode_clipboard(&pair, 4).unwrap(), "😀");
    assert!(decode_clipboard(&pair, 3).is_err());
    assert!(decode_clipboard(&[0xd800], 2).is_err());
    assert_eq!(decode_clipboard(&[0], 0).unwrap(), "");
    for size in [33 << 20, 64 << 20] {
        assert!(clipboard_size(true, (size + 1) * 2).is_ok());
        assert!(clipboard_size(true, (size + 8) * 2).is_ok());
    }
    assert!(clipboard_size(true, (128 << 20) + 8192).is_err());
}

#[test]
fn retained_frame_permit_never_waits_for_another_window() {
    let frames = FrameWait {
        dirty: vec![0,1], paced: vec![1], handles: vec![HANDLE(1 as _),HANDLE(2 as _)], ..Default::default()
    };
    assert_eq!(frames.active().1, 0);
}

#[test]
fn skipped_animation_waits_one_tick_until_input_or_exposure() {
    use std::time::{Duration, Instant};
    let now = Instant::now();
    let sync = FrameSync::default();
    sync.skipped.set(true);
    sync.after_frame(true, now);
    assert_eq!((0..16).filter(|ms| sync.pending(now + Duration::from_millis(*ms)).is_none()).count(), 0);
    assert!(sync.pending(now + Duration::from_millis(16)).is_none());
    sync.exposed.set(true);
    assert!(sync.pending(now).is_none());
    sync.exposed.set(false);
    sync.after_frame(true, now);
    assert!(sync.pending(now).is_none());
}

#[test]
fn hub_burst_yields_after_one_batch_with_timer_and_frame_pending() {
    let delivery = crate::hub_queue::Delivery::default();
    let pending = Cell::new(false);
    let signal = || { pending.set(true); true };
    for _ in 0..1056 { delivery.post(signal, || panic!()); }
    let seen = Cell::new(0);
    let timer = Cell::new(true);
    let drain = || delivery.drain(|| seen.set(seen.get()+1), || { signal(); });
    let mut frames = 0;
    while pending.get() {
        let before = seen.get();
        assert!(pump_pass(HWND::default(), |priority| {
            if priority && timer.replace(false) { return Some(MSG { message: WM_TIMER, ..Default::default() }); }
            pending.replace(false).then_some(MSG { message: WM_HUB_EVENT, ..Default::default() })
        }, |msg| if msg.message == WM_HUB_EVENT { drain(); }));
        drain();
        frames += 1;
        assert!(!timer.get());
        assert_eq!(seen.get() - before, 32);
    }
    assert_eq!((seen.get(),frames), (1056,33));
}

#[test]
fn failed_creation_and_nested_destroy_release_node_once() {
    with_test_window(1, |window| unsafe {
        let hwnd = window.hwnd();
        for nested in [false, true] {
            let node = Rc::new(());
            let weak = Rc::downgrade(&node);
            attach(hwnd, Rc::into_raw(node).cast());
            let callback = nested.then(|| retain::<()>(hwnd).unwrap());
            detach::<()>(hwnd);
            detach::<()>(hwnd);
            assert!(retain::<()>(hwnd).is_none());
            assert_eq!(weak.strong_count(), usize::from(nested));
            drop(callback);
            assert_eq!(weak.strong_count(), 0);
            assert_eq!(GetWindowLongPtrW(hwnd, GWLP_USERDATA), 0);
        }
    });
}

#[test]
fn clipboard_transfers_only_on_success() {
    for success in [false, true] {
        let memory = unsafe { Owned::new(GlobalAlloc(GMEM_MOVEABLE, 16).unwrap()) };
        let raw = *memory;
        assert_eq!(transfer_clipboard(memory, |handle| {
            assert_eq!(handle.0, raw.0);
            success
        }), success);
        if success {
            let transferred = unsafe { Owned::new(raw) };
            assert!(unsafe { GlobalSize(*transferred) } >= 16);
        }
    }
}

#[test]
fn missing_ime_context_leaves_preedit_empty() {
    use windows::Win32::UI::Input::Ime::ImmAssociateContext;
    with_test_window(1, |window| unsafe {
        let hwnd = window.hwnd();
        let previous = ImmAssociateContext(hwnd, HIMC::default());
        assert!(ImeContext::acquire(hwnd).is_none());
        assert!(composition(hwnd).text.is_empty());
        ImmAssociateContext(hwnd, previous);
        if !previous.is_invalid() {
            let context = ImeContext::acquire(hwnd).unwrap();
            assert_eq!(context.1, previous);
        }
    });
    let text = preedit_from_utf16(&[0xd83d, 0xde42, 65], 2);
    assert_eq!(text.cursor, Some(4));
}

struct Probe {
    windows: WindowId,
    start: aster_core::config::StartState,
    frames: Rc<Cell<usize>>,
    session_save: Option<std::sync::mpsc::Receiver<()>>,
}

static SESSION_SAVED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

type ProbeCheck = fn(&Node<Probe>);

thread_local! {
    static PROBE: Cell<Option<(ProbeCheck, std::thread::Result<()>)>> = const { Cell::new(None) };
}

unsafe extern "system" fn probe_callback(hwnd: HWND, _: u32, timer: usize, _: u32) {
    let _ = KillTimer(Some(hwnd), timer);
    let Some((check, _)) = PROBE.take() else { return };
    let node = retain::<Node<Probe>>(hwnd).unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check(&node)));
    PROBE.set(Some((check, result)));
    for node in node.shared().nodes().iter() { node.window.close(); }
}

impl WindowHandler<Win32> for Probe {
    fn created(&mut self, window: &Win32Window, _: bool) -> aster_core::config::StartState {
        if window.id < self.windows {
            window.open_window(WindowOptions { title: String::new(), frame: WindowFrame::Custom, placement: None, dark: false, visible: false });
        } else {
            unsafe { SetTimer(Some(window.hwnd()), 77, 1, Some(probe_callback)); }
        }
        self.start
    }
    fn event(&mut self, _: &Win32Window, event: Event) {
        if !matches!(event, Event::SessionEnding) { return; }
        let (saving, saved) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(150));
            SESSION_SAVED.store(true, std::sync::atomic::Ordering::Release);
            drop(saving);
        });
        self.session_save = Some(saved);
    }
    fn take_session_save(&mut self) -> Option<std::sync::mpsc::Receiver<()>> { self.session_save.take() }
    fn hit_test(&mut self, _: &Win32Window, _: f32, _: f32) -> HitArea { HitArea::Client }
    fn woken(&mut self, _: &Win32Window) {}
    fn redraw(&mut self, _: &Win32Window) { self.frames.set(self.frames.get() + 1); }
    fn destroyed(&mut self, _: &Win32Window) {}
}

fn probe_windows(windows: WindowId, start: aster_core::config::StartState, check: ProbeCheck) {
    let _alone = window_loop();
    PROBE.set(Some((check, Err(Box::new("probe did not run")))));
    let options = WindowOptions { title: String::new(), frame: WindowFrame::Custom, placement: None, dark: false, visible: false };
    Win32::new().unwrap().run(options, Probe { windows, start, frames: Rc::default(), session_save: None }).unwrap();
    if let Err(panic) = PROBE.take().unwrap().1 { std::panic::resume_unwind(panic); }
}

#[test]
fn full_screen_window_covers_the_monitor_after_scale_and_display_changes() {
    probe_windows(1, aster_core::config::StartState::FullScreen, |node| unsafe {
        let hwnd = node.window.hwnd();
        let bounds = || {
            let mut rect = RECT::default();
            GetWindowRect(hwnd, &mut rect).unwrap();
            rect
        };
        let full = bounds();
        let small = RECT { left: full.left + 40, top: full.top + 40, right: full.left + 840, bottom: full.top + 640 };
        let dpi = node.window.dpi.get() as usize;
        SendMessageW(hwnd, WM_DPICHANGED, Some(WPARAM(dpi << 16 | dpi)), Some(LPARAM(&small as *const RECT as isize)));
        assert_eq!(bounds(), full);
        SetWindowPos(hwnd, None, small.left, small.top, 800, 600, SWP_NOZORDER | SWP_NOACTIVATE).unwrap();
        assert_eq!(bounds(), small);
        SendMessageW(hwnd, WM_DISPLAYCHANGE, Some(WPARAM(32)), Some(LPARAM(0)));
        assert_eq!(bounds(), full);
        assert!(node.window.is_fullscreen());
        SendMessageW(hwnd, WM_SIZE, Some(WPARAM(SIZE_MINIMIZED as usize)), Some(LPARAM(0)));
        SetWindowPos(hwnd, None, small.left, small.top, 800, 600, SWP_NOZORDER | SWP_NOACTIVATE).unwrap();
        assert_eq!(bounds(), full);
        assert_eq!(node.window.size.get(), ((full.right - full.left) as u32, (full.bottom - full.top) as u32));
    });
}

#[test]
fn moving_a_window_keeps_drawing_pending_frames_of_every_window() {
    probe_windows(2, aster_core::config::StartState::Normal, |node| unsafe {
        let hwnd = node.window.hwnd();
        let nodes = node.shared().nodes();
        assert_eq!(nodes.len(), 2);
        let frames = node.shared().handler.borrow().frames.clone();
        let settle = || for node in nodes.iter() { node.window.redraw.set(false); node.window.sync.defer.set(None); node.window.sync.exposed.set(false); };
        let tick = || {
            let before = frames.get();
            SendMessageW(hwnd, WM_TIMER, Some(WPARAM(MOVE_TIMER)), Some(LPARAM(0)));
            frames.get() - before
        };
        settle();
        SendMessageW(hwnd, WM_ENTERSIZEMOVE, None, None);
        assert_eq!(tick(), 0);
        for node in nodes.iter() { node.window.request_redraw(); }
        assert_eq!(tick(), 2);
        assert_eq!(tick(), 0);
        nodes[0].window.sync.defer.set(Some(std::time::Instant::now() + std::time::Duration::from_secs(60)));
        for node in nodes.iter() { node.window.redraw.set(true); }
        assert_eq!(tick(), 1);
        settle();
        SendMessageW(hwnd, WM_EXITSIZEMOVE, None, None);
        assert!(KillTimer(Some(hwnd), MOVE_TIMER).is_err());
        SendMessageW(hwnd, WM_ENTERSIZEMOVE, None, None);
        DestroyWindow(hwnd).unwrap();
        assert!(KillTimer(Some(hwnd), MOVE_TIMER).is_err());
        assert_eq!(node.shared().nodes().len(), 1);
    });
}

#[test]
fn hotkey_without_windows_opens_exactly_one_window() {
    struct Background { created: usize, hotkeys: Rc<Cell<usize>> }
    impl WindowHandler<Win32> for Background {
        fn created(&mut self, _: &Win32Window, _: bool) -> aster_core::config::StartState { self.created += 1; Default::default() }
        fn event(&mut self, _: &Win32Window, event: Event) { if matches!(event, Event::GlobalHotkey) { self.hotkeys.set(self.hotkeys.get() + 1); } }
        fn hit_test(&mut self, _: &Win32Window, _: f32, _: f32) -> HitArea { HitArea::Client }
        fn redraw(&mut self, _: &Win32Window) {}
        fn woken(&mut self, _: &Win32Window) {}
        fn destroyed(&mut self, _: &Win32Window) {}
    }
    let _alone = window_loop();
    let system = Win32::new().unwrap();
    let options = WindowOptions { title: String::new(), frame: WindowFrame::Custom, placement: None, dark: false, visible: false };
    unsafe {
        let _class = WindowClass::register::<Background>(system.hinst).unwrap();
        let hotkeys = Rc::new(Cell::new(0));
        let shared = Shared::new(&system, options, Background { created: 0, hotkeys: hotkeys.clone() }).unwrap();
        let _scope = DispatchScope(&shared);
        let ctx = (&shared as *const Shared<Background>).cast();
        for _ in 0..3 { hub_dispatch::<Background>(ctx, WM_HOTKEY, WPARAM(0), LPARAM(0)); }
        hub_dispatch::<Background>(ctx, WM_HUB_EVENT, WPARAM(0), LPARAM(0));
        assert_eq!((shared.handler.borrow().created, shared.nodes().len(), hotkeys.get()), (1, 1, 0));
        hub_dispatch::<Background>(ctx, WM_HOTKEY, WPARAM(0), LPARAM(0));
        hub_dispatch::<Background>(ctx, WM_HUB_EVENT, WPARAM(0), LPARAM(0));
        assert_eq!((shared.handler.borrow().created, shared.nodes().len(), hotkeys.get()), (1, 1, 1));
    }
}

#[test]
fn ending_the_system_session_returns_only_after_the_session_is_saved() {
    probe_windows(1, aster_core::config::StartState::Normal, |node| unsafe {
        let hwnd = node.window.hwnd();
        SendMessageW(hwnd, WM_ENDSESSION, Some(WPARAM(0)), Some(LPARAM(0)));
        assert!(!SESSION_SAVED.load(std::sync::atomic::Ordering::Acquire));
        SendMessageW(hwnd, WM_ENDSESSION, Some(WPARAM(1)), Some(LPARAM(0)));
        assert!(SESSION_SAVED.load(std::sync::atomic::Ordering::Acquire));
        assert!(node.shared().nodes().is_empty());
    });
}
