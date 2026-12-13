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
