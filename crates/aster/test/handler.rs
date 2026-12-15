use super::*;
use crate::cli::{Command, Request};

#[test]
fn open_on_start_only_controls_the_first_window_without_a_restored_session() {
    let new_app = |open: bool| App::new(
        Config::parse(&format!("[terminal]\nopen-on-start = {open}")).unwrap(),
        vec![Profile::new("local:a", "A", "shell", &[])], true, None, Arc::new(|| {}),
    );
    let mut initial = new_app(true);
    initialize_tabs(&mut initial, None, true, None);
    assert_eq!(initial.tab_count(), 1);
    let saved = initial.session_snapshot();
    let mut start = new_app(false);
    initialize_tabs(&mut start, None, true, None);
    assert_eq!(start.tab_count(), 0);
    initialize_tabs(&mut start, Some(saved), true, None);
    assert_eq!(start.tab_count(), 1);
    let mut next = new_app(false);
    initialize_tabs(&mut next, None, false, None);
    assert_eq!(next.tab_count(), 1);
    let mut paste = new_app(false);
    initialize_tabs(&mut paste, None, true, Some(&Command::Paste { text: "a".into() }));
    assert_eq!(paste.tab_count(), 1);
    let mut explicit = new_app(true);
    initialize_tabs(&mut explicit, None, true, Some(&Command::Profile { name: "A".into() }));
    assert_eq!(explicit.tab_count(), 0);
}

#[test]
fn startup_paste_opens_a_tab_in_an_empty_restored_workspace() {
    let mut app = App::new(Config::default(), vec![Profile::new("local:a", "A", "shell", &[])], true, None, Arc::new(|| {}));
    let saved = WindowState { workspace: Some("Build".into()), ..WindowState::default() };
    let request = Request { cwd: None, command: Command::Paste { text: "hello".into() } };
    populate_window(&mut app, Some(saved), true, Some(request), false, false);
    assert_eq!(app.tab_count(), 1);
    assert_eq!(app.snapshot().workspace.as_deref(), Some("Build"));
}

#[test]
fn background_wakes_preserve_the_first_request_and_queue_one_window() {
    let (tx, rx) = std::sync::mpsc::channel();
    let mut startup = None;
    let requests = Some(&rx);
    assert!(!queue_background_request(&mut startup, requests));
    tx.send(String::new()).unwrap();
    tx.send(Request { cwd: None, command: Command::Hidden }.encode()).unwrap();
    let first = Request { cwd: None, command: Command::Profile { name: "Build".into() } };
    let next = Request { cwd: None, command: Command::Window };
    tx.send(first.encode()).unwrap();
    tx.send(next.encode()).unwrap();
    assert!(queue_background_request(&mut startup, requests));
    assert!(!queue_background_request(&mut startup, requests));
    assert_eq!(startup.take(), Some(first));
    assert_eq!(Request::decode(&rx.try_recv().unwrap()), Some(next));
    assert!(!queue_background_request(&mut startup, requests));
}

#[test]
fn only_closed_tabs_are_kept_from_saved_windows_in_one_window() {
    use aster_core::session::WindowState;
    let saved: WindowState = serde_json::from_str(r#"{"tabs":[],"active":0,"closed":[]}"#).unwrap();
    assert!(closed_only(vec![saved.clone(), saved]).is_empty());
}

#[test]
fn first_window_launch_never_prints_to_the_parent_console() {
    for command in [Command::Profile { name: "Build".into() }, Command::Run { command: vec!["build".into()], pause: false, dir: None }] {
        let mut app = App::new(Config::default(), vec![Profile::new("local:a", "Build", "shell", &[])], true, None, Arc::new(|| {}));
        populate_window(&mut app, None, true, Some(Request { command, cwd: None }), false, false);
        assert!(app.cli_focused_id().is_some());
        assert_eq!(app.tab_count(), 1);
    }
}

#[test]
fn queued_launch_from_tray_has_no_extra_default_tab() {
    let mut app = App::new(Config::default(), vec![Profile::new("local:a", "Build", "shell", &[])], true, None, Arc::new(|| {}));
    populate_window(&mut app, None, true, None, false, true);
    assert_eq!(app.tab_count(), 0);
    assert!(app.open_named_profile("Build"));
    assert_eq!(app.tab_count(), 1);
}

#[test]
fn internal_close_records_primary_geometry_before_closing() {
    let mut app = App::new(Config::default(), Vec::new(), true, None, Arc::new(|| {}));
    app.run(aster_core::keymap::Action::CloseWindow);
    assert!(app.take_effects().iter().any(|effect| matches!(effect, Effect::Close)));
    for (primary, fullscreen, docked, expected) in [(true, false, false, true), (true, true, false, false), (true, false, true, false), (false, false, false, false)] {
        let saved = std::cell::Cell::new(None);
        let placement = aster_platform::Placement { x: 150, y: 120, width: 1100, height: 700, maximized: false };
        close_with_placement(primary, fullscreen, docked, || saved.set(Some(placement)), || assert_eq!(saved.get(), expected.then_some(placement)));
    }
}

#[test]
fn rejected_profile_keeps_existing_pane_and_never_returns_its_id() {
    let mut app = App::new(Config::default(), vec![Profile::new("local:a", "Build", "shell", &[])], true, None, Arc::new(|| {}));
    app.open_default_tab();
    let first = app.cli_focused_id().unwrap();
    assert!(launch_pane(&mut app, Command::Profile { name: "missing".into() }, None).is_err());
    assert_eq!(app.cli_focused_id(), Some(first));
    assert_eq!(app.tab_count(), 1);
    let next = launch_pane(&mut app, Command::Profile { name: "Build".into() }, None).unwrap();
    assert_ne!(first, next);
}

#[test]
fn pointer_motion_skips_panel_and_sleep_scans() {
    let mut outputs = HashMap::new();
    let mut windows: Vec<_> = (0..4).map(|id| {
        let mut app = App::new(Config::default(), vec![Profile::new("local:a", "Build", "shell", &[])], true, None, Arc::new(|| {}));
        for _ in 0..32 {
            assert!(app.open_named_profile("Build"));
            if id == 0 { outputs.insert(app.cli_focused_id().unwrap(), crate::session::RawOutput::default()); }
        }
        app.take_effects();
        app
    }).collect();
    let mut checks = 0;
    let mut probes = 0;
    for n in 0..1000 {
        let event = Event::MouseMove { x: (n % 100) as f32, y: 4.0 };
        let mut maintain = maintain_sessions(&event);
        windows[0].on_event(event);
        for effect in windows[0].take_effects() {
            maintain |= session_effect(&effect);
        }
        if maintain {
            outputs.retain(|pane, _| {
                checks += 1;
                windows[0].terminal(*pane).is_some()
            });
            assert!(!windows.iter().any(|app| { probes += 1; app.needs_awake() }));
        }
    }
    eprintln!("motion events=1000 pane_checks={checks} awake_probes={probes}");
    assert_eq!(outputs.len(), 32);
    assert_eq!((checks, probes), (0, 0));
    assert!(maintain_sessions(&Event::Timer));
    assert!(session_effect(&Effect::Close));
}

#[derive(Clone)]
struct TestWake;

impl Waker for TestWake {
    fn wake(&self) {}
}

#[test]
fn failed_search_worker_finishes_request() {
    let (tx, rx) = unbounded();
    let events = StoreEvents { tx, waker: TestWake };
    let (send, queries) = std::sync::mpsc::channel();
    let work = aster_core::file_finder::Work { id: 8, generation: Arc::new(4.into()), queries, cwd: None, pid: None, fallback: None };
    crate::worker::fail_after(0);
    events.file_search(1, work, |_| panic!());
    let StoreEvent::FileSearch(1, reply) = rx.try_recv().unwrap() else { panic!() };
    assert_eq!((reply.id, reply.generation, reply.done), (8, 4, true));
    assert!(reply.hits.is_empty() && reply.error.is_some());
    assert!(send.send((5, String::new())).is_err());
}

#[test]
fn failed_request_returns_its_data_once_and_allows_retry() {
    let (tx, rx) = unbounded();
    let events = StoreEvents { tx, waker: TestWake };
    let submit = || events.request("aster-test", String::from("folder"),
        |dir| StoreEvent::WorkspaceRoot(1, 2, dir, Some("root".into())),
        |dir, _| StoreEvent::WorkspaceRoot(1, 2, dir, None));
    crate::worker::fail_after(0);
    submit();
    submit();
    for root in [None, Some("root")] {
        let StoreEvent::WorkspaceRoot(1, 2, dir, result) = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap() else { panic!() };
        assert_eq!(dir, "folder");
        assert_eq!(result.as_deref(), root);
    }
    assert!(rx.is_empty());
}
