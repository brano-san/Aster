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
    populate_window(&mut app, Some(saved), true, Some(request), false, QueuedLaunch::None);
    assert_eq!(app.tab_count(), 1);
    assert_eq!(app.snapshot().workspace.as_deref(), Some("Build"));
}

#[test]
fn background_wakes_preserve_the_first_request_and_queue_one_window() {
    let mut queue = LaunchQueue::default();
    assert!(!queue.queue_background());
    queue.deferred.push(String::new());
    queue.deferred.push(Request { cwd: None, command: Command::Hidden }.encode());
    let first = Request { cwd: None, command: Command::Profile { name: "Build".into() } };
    let next = Request { cwd: None, command: Command::Window };
    queue.deferred.extend([first.encode(), next.encode()]);
    assert!(queue.queue_background());
    assert!(!queue.queue_background());
    assert_eq!(queue.startup.take(), Some(first));
    assert!(queue.queue_background());
    assert_eq!(queue.startup.take(), Some(next));
    assert!(!queue.queue_background());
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
        populate_window(&mut app, None, true, Some(Request { command, cwd: None }), false, QueuedLaunch::None);
        assert!(app.cli_focused_id().is_some());
        assert_eq!(app.tab_count(), 1);
    }
}

#[test]
fn queued_launch_from_tray_has_no_extra_default_tab() {
    let mut app = App::new(Config::default(), vec![Profile::new("local:a", "Build", "shell", &[])], true, None, Arc::new(|| {}));
    populate_window(&mut app, None, true, None, false, QueuedLaunch::OpensTab);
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
    assert!(launch_pane(&mut app, Command::Profile { name: "missing".into() }, None, true).is_err());
    assert_eq!(app.cli_focused_id(), Some(first));
    assert_eq!(app.tab_count(), 1);
    let next = launch_pane(&mut app, Command::Profile { name: "Build".into() }, None, true).unwrap().unwrap();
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

#[test]
fn deferred_profile_is_accepted_once_only_without_an_id_request() {
    use aster_core::input::{Event, Key, Mods};
    for require_id in [false, true] {
        let local = Profile::new("local:a", "Shell", "shell", &[]);
        let mut template = Profile::new("custom:t", "Template", "", &[]);
        let mut options = aster_core::layout_start::Options::default();
        options.params.insert("project".into(), "default".into());
        template.layout = Some(aster_core::session::ProfileLayout::Pane { profile: local.id.clone(), cwd: None, options: Box::new(options) });
        let mut app = App::new(Config::default(), vec![local, template], true, None, Arc::new(|| {}));
        app.open_default_tab();
        let launch = launch_pane(&mut app, Command::Profile { name: "Template".into() }, None, require_id);
        assert_eq!(launch.is_ok(), !require_id);
        assert_eq!(app.tab_count(), 1);
        app.on_event(Event::Key { key: Key::Enter, mods: Mods::NONE, pressed: true });
        assert_eq!(app.tab_count(), if require_id { 1 } else { 2 });
    }
}

#[test]
fn resumed_shell_has_one_owner_in_either_restore_order() {
    let open = || {
        let mut app = App::new(Config::default(), vec![Profile::new("local:a", "Build", "shell", &[])], true, None, Arc::new(|| {}));
        app.open_default_tab();
        app
    };
    let mut previous = open();
    let mut resumed = open();
    let old = previous.cli_focused_id().unwrap();
    let new = resumed.cli_focused_id().unwrap();
    previous.set_pane_host_id(old, Some(42));
    crate::local_spawn::claim_host(&mut previous, None, 42);
    crate::local_spawn::claim_host(&mut resumed, Some(new), 42);
    let snapshots = [previous.session_snapshot(), resumed.session_snapshot()];
    assert_eq!(crate::pty_host::restore_ids(&snapshots), [None, Some(42)]);
    let [old, new] = snapshots;
    assert_eq!(crate::pty_host::restore_ids(&[new, old]), [Some(42), None]);
}

#[test]
fn locked_launch_rejects_both_id_modes_without_late_execution() {
    let mut queue = Vec::new();
    for command in [Command::Profile { name: "missing".into() }, Command::Run { command: vec!["run".into()], pause: false, dir: None }] {
        for print_id in [false, true] {
            let request = Request { command: command.clone(), cwd: None };
            assert_eq!(defer_forward(&mut queue, request, print_id), Err("configuration is locked".into()));
        }
    }
    assert!(queue.is_empty());
    let request = Request { cwd: None, command: Command::Window };
    assert_eq!(defer_forward(&mut queue, request.clone(), false), Ok(String::new()));
    assert_eq!(queue, [request.encode()]);
}

use aster_gfx::text::{FontMetrics, FontStyle, Gfx, GlyphBitmap, GlyphKey, ShapedText, TextBackend};

pub(crate) struct Font;
impl TextBackend for Font {
    fn shape(&mut self, text: &str, _: FontStyle, out: &mut ShapedText) {
        out.glyphs.clear();
        out.width = text.len() as f32 * 8.0;
    }
    fn rasterize(&mut self, _: GlyphKey, _: &mut GlyphBitmap) -> bool { false }
    fn metrics(&mut self, _: FontStyle) -> FontMetrics { FontMetrics { ascent: 12.0, descent: 4.0 } }
}

#[test]
fn retry_timer_requests_a_real_frame_and_spawns_the_pending_pane_once() {
    use std::time::{Duration, Instant};
    let now = Instant::now();
    let mut surface = crate::render_state::Retry::default();
    let mut app = App::new(Config::default(), vec![Profile::new("local:a", "A", "shell", &[])], true, None, Arc::new(|| {}));
    app.open_default_tab();
    let mut gfx = Gfx::new(Font, 1024);
    let mut renderer = None;
    let mut frames = 0;
    let mut starts = 0;
    let mut requests = 0;
    let mut attempts = 0;
    let viewport = (1000, 700, 1.0, false);
    let mut create = || {
        attempts += 1;
        if attempts == 1 { Err(()) } else { Ok(()) }
    };
    assert!(prepare_frame(&mut surface, &mut renderer, &mut app, &mut gfx, &mut create, viewport).is_err());
    assert_eq!(surface.failed(now), Some(100));
    assert!(!app.take_effects().iter().any(|e| matches!(e, Effect::Spawn { .. })));
    surface.on_timer(now + Duration::from_millis(100), |_| panic!(), || requests += 1);
    assert_eq!(requests, 1);
    for _ in 0..2 {
        assert!(prepare_frame(&mut surface, &mut renderer, &mut app, &mut gfx, &mut create, viewport).unwrap());
        frames += 1;
        starts += app.take_effects().iter().filter(|e| matches!(e, Effect::Spawn { .. })).count();
        assert_eq!(starts, 1);
    }
    assert_eq!((attempts, frames), (2, 2));
}

#[test]
fn connection_survives_backlog_and_is_consumed_once_by_the_current_launch() {
    let (tx, rx) = unbounded();
    let events = StoreEvents { tx, waker: TestWake };
    for _ in 0..128 { events.post(StoreEvent::SerialPorts(1, 2, 1, Ok(Vec::new()))); }
    let notice = crate::session::ConnectionNotice::default();
    let callback = notice.clone();
    let mut owners = HashMap::from([(1, notice)]);
    let moved = owners.remove(&1).unwrap();
    owners.insert(2, moved);
    callback.connected();
    events.post(StoreEvent::StreamConnected(2, 2));
    let moved = owners.remove(&2).unwrap();
    owners.insert(3, moved);
    assert_eq!(rx.try_iter().take(128).count(), 128);
    assert!(owners[&3].take());
    assert!(!owners[&3].take());
    owners.insert(3, crate::session::ConnectionNotice::default());
    callback.connected();
    assert!(matches!(rx.try_recv(), Ok(StoreEvent::StreamConnected(2, 2))));
    assert!(!owners[&3].take());
}

#[test]
fn window_close_probes_all_pids_once() {
    let (wake, ready) = unbounded();
    let mut app = App::new(Config::default(), vec![Profile::new("local:a", "A", "shell", &[])], true, None, Arc::new(move || wake.send(()).unwrap()));
    for _ in 0..33 { app.open_default_tab(); }
    for (i, pane) in app.cli_panes().iter().enumerate() { app.set_pane_pid(pane.id, (i % 32 + 1) as u32); }
    let (tx, rx) = unbounded();
    install_close_probe(&mut app, Arc::new(move |pids| {
        tx.send(pids.to_vec()).unwrap();
        Err(std::io::ErrorKind::PermissionDenied.into())
    }));
    ready.try_iter().for_each(drop);
    app.on_event(Event::CloseRequested);
    ready.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
    app.woken();
    let calls = rx.try_iter().collect::<Vec<_>>();
    eprintln!("process_snapshots={}", calls.len());
    assert_eq!(calls, vec![(1..=32).collect::<Vec<_>>()]);
    assert!(app.close_confirm().is_some());
    assert_eq!(app.tab_count(), 33);
}

#[test]
fn cli_send_before_first_frame_has_one_outcome() {
    for len in [1, 65537] {
        let mut app = App::new(Config::default(), vec![Profile::new("local:a", "A", "shell", &[])], true, None, Arc::new(|| {}));
        app.set_viewport(1000, 700, 1.0);
        app.open_default_tab();
        let pane = app.cli_focused_id().unwrap();
        app.take_effects();
        let result = cli_input(&mut app, pane, "x".repeat(len), false);
        app.frame(&mut Gfx::new(Font, 1024), false);
        let write = |e: &Effect| matches!(e, Effect::Write { .. } | Effect::StreamPaste { .. });
        assert!(!app.take_effects().iter().any(write));
        assert!(result.is_err());
        let effects = cli_input(&mut app, pane, "x".repeat(len), true).unwrap();
        assert_eq!(effects.iter().filter(|e| write(e)).count(), 1);
    }
}

#[test]
fn idle_probe_targets_origin() {
    #[derive(Clone, Default)]
    struct Sink(Arc<aster_platform::window_wake::Targets>);
    impl Waker for Sink {
        fn wake(&self) { self.0.request(None); }
        fn wake_window(&self, id: WindowId) { self.0.request(Some(id)); }
        fn wake_effects(&self, id: WindowId) { self.0.effects(id); }
    }
    let (tx, rx) = unbounded();
    let events = StoreEvents { tx, waker: Sink::default() };
    let (mut full, mut effects) = (0, 0);
    for id in 0..30 {
        events.post(StoreEvent::ForegroundChildren(3, vec![(id, 1, None)]));
        let StoreEvent::ForegroundChildren(3, _) = rx.try_recv().unwrap() else { panic!() };
        events.waker.0.take().dispatch_with(0..8, |id| *id, |id, normal| {
            if normal { full += 1; } else { assert_eq!(id, 3); effects += 1; }
        });
    }
    eprintln!("probe_windows=8 replies=30 full_wakes={full} effect_wakes={effects}");
    assert_eq!((full, effects), (0, 30));
}

#[test]
fn cwd_wake_steady() {
    let open = |private| {
        let mut profile = Profile::new("local:a", "Shell", "shell", &[]);
        profile.private = private;
        let mut app = App::new(Config::default(), vec![profile], true, None, Arc::new(|| {}));
        app.open_default_tab();
        app
    };
    let app = open(false);
    let cwd = format!("C:/{}", "x".repeat(117));
    let terminal = app.focused_terminal().unwrap();
    terminal.lock().set_cwd(Some(cwd.clone()));
    let mut folders = vec![cwd.clone()];
    let mut copies = 0;
    for _ in 0..10_000 {
        if let Some(candidate) = folder_candidate(&app, &folders) {
            assert!(!aster_core::jump_list::remember_folder(&mut folders, &candidate));
            copies += 1;
        }
    }
    eprintln!("cwd_wakes=10000 folder_copies={copies} copied_bytes={}", copies * cwd.len());
    assert_eq!(copies, 0);
    folders.clear();
    assert_eq!(folder_candidate(&app, &folders), Some(cwd.clone()));
    folders.push(cwd.clone());
    terminal.lock().set_cwd(Some(cwd.to_ascii_uppercase().replace('/', "\\")));
    if let Some(candidate) = folder_candidate(&app, &folders) {
        assert!(!aster_core::jump_list::remember_folder(&mut folders, &candidate));
    }
    let private = open(true);
    private.focused_terminal().unwrap().lock().set_cwd(Some("C:/private".into()));
    assert_eq!(folder_candidate(&private, &folders), None);
    terminal.lock().set_cwd(Some("C:/next".into()));
    assert_eq!(folder_candidate(&app, &folders).as_deref(), Some("C:/next"));
}

#[test]
fn failed_open_replies_once_to_original_window() {
    let (tx, rx) = unbounded();
    let events = StoreEvents { tx, waker: TestWake };
    for kind in [std::io::ErrorKind::WouldBlock, std::io::ErrorKind::Other] {
        events.open_reply(18)(Err(kind.into()));
        assert!(matches!(rx.try_recv(), Ok(StoreEvent::OutputPathError(18))));
        assert!(rx.try_recv().is_err());
        events.edit_reply(18)(Err(crate::edit_open::Failure::Launch(kind.into())));
        assert!(matches!(rx.try_recv(), Ok(StoreEvent::OutputPathError(18))));
        assert!(rx.try_recv().is_err());
    }
    events.edit_reply(18)(Err(crate::edit_open::Failure::Refused));
    assert!(matches!(rx.try_recv(), Ok(StoreEvent::EditRefused(18))));
    assert!(rx.try_recv().is_err());
}

#[test]
fn a_failed_password_save_reaches_the_window_that_asked() {
    let (tx, rx) = unbounded();
    let events = StoreEvents { tx, waker: TestWake };
    events.save_reply(9)(Ok(None));
    assert!(rx.try_recv().is_err());
    events.save_reply(9)(Err(VaultIssue::SaveFailed));
    assert!(matches!(rx.try_recv(), Ok(StoreEvent::SecretFailed(9, VaultIssue::SaveFailed))));
}

#[test]
fn every_export_failure_reaches_the_window_that_asked() {
    let dir = crate::test_dir::TestDir::new("export-failure");
    std::fs::write(dir.join("exports"), "file").unwrap();
    let (tx, rx) = unbounded();
    let events = StoreEvents { tx, waker: TestWake };
    let export = |dir: Option<PathBuf>| {
        events.export(7, dir, "aster-export", "command-1.md".into(), |dir, name| crate::export_file::create(&dir.join("exports"), name, |_| Ok(())));
        let StoreEvent::Exported(7, name, Err(error)) = rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap() else { panic!() };
        assert_eq!(name, "command-1.md");
        error
    };
    assert!(!export(Some(dir.to_path_buf())).is_empty());
    assert_eq!(export(None), "Config folder unavailable");
    crate::worker::fail_after(0);
    assert_eq!(export(Some(dir.to_path_buf())), "thread unavailable");
    assert!(rx.try_recv().is_err());
}

thread_local! {
    pub static FOLDER_LOCKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[test]
fn equivalent_folder_wakes_never_copy_or_touch_private_terminals() {
    let path = "c:\\work\\";
    let folders = vec!["C:/Work".to_owned()];
    let mut copies = 0;
    for id in ["local:a","ssh:remote","local:private"] {
        let mut profile = Profile::new(id,"Test","shell",&[]);
        profile.private = id == "local:private";
        let mut app = App::new(Config::default(), vec![profile], true, None, Arc::new(|| {}));
        app.open_default_tab();
        app.focused_terminal().unwrap().lock().set_cwd(Some(path.into()));
        FOLDER_LOCKS.set(0);
        for _ in 0..10_000 {
            copies += usize::from(folder_candidate(&app, &folders).is_some());
        }
        assert_eq!(FOLDER_LOCKS.get(), if id == "local:a" { 10_000 } else { 0 });
    }
    eprintln!("MEASURE equivalent folder copies={copies} bytes={}", copies * path.len());
    assert_eq!(copies, 0);
}

#[test]
fn drained_effects_reuse_the_same_window_capacity() {
    let run = |reuse: bool| {
        let mut app = App::new(Config::default(), vec![Profile::new("local:a","A","shell",&[])], true, None, Arc::new(|| {}));
        app.open_default_tab();
        app.take_effects();
        let mut delivered = 0;
        let (_, _, bytes) = crate::session_writer::allocations(|| {
            for _ in 0..128 {
                app.run(aster_core::keymap::Action::NewWindow);
                let mut effects = app.take_effects();
                delivered += effects.drain(..).count();
                recycle_effects(reuse.then_some(&mut app), effects);
            }
        });
        (delivered,bytes)
    };
    let (sent, before) = run(false);
    let (received, after) = run(true);
    eprintln!("WIRE effects={received} bytes={before}->{after}");
    assert_eq!(sent,received);
    assert!(received >= 128 && after < before);
}

fn background_paste(text: &str, deadline: u64) -> (QueuedLaunch, std::sync::mpsc::Receiver<Result<String, String>>) {
    let (reply, result) = std::sync::mpsc::channel();
    let request = Request { command: Command::Paste { text: text.into() }, cwd: None };
    let request = serde_json::to_string(&crate::cli::Query::Forward { request, print_id: false, deadline }).unwrap();
    let mut waiting = vec![aster_platform::instance::Query { request, reply }];
    let queued = QueuedLaunch::take(&mut waiting, None);
    assert!(waiting.is_empty());
    (queued, result)
}

#[test]
fn queued_paste_from_background_delivers_once() {
    for saved in [None, Some(WindowState { workspace: Some("Build".into()), ..Default::default() })] {
        let mut config = Config::default();
        config.terminal.open_on_start = false;
        let mut app = App::new(config, vec![Profile::new("local:a", "Shell", "shell", &[])], true, None, Arc::new(|| {}));
        let (queued, reply) = background_paste("hello", u64::MAX);
        populate_window(&mut app, saved, true, None, false, queued);
        assert_eq!(reply.try_recv().unwrap(), Ok(String::new()));
        assert_eq!(app.tab_count(), 1);
        let id = app.cli_focused_id().unwrap();
        app.set_viewport(1000, 700, 1.0);
        let mut gfx = Gfx::new(Font, 1024);
        for _ in 0..2 { app.frame(&mut gfx, false); }
        let events: Vec<_> = app.take_effects().into_iter().filter_map(|effect| match effect {
            Effect::Spawn { pane, .. } => Some((pane, Vec::new())),
            Effect::Write { pane, bytes, origin: Some(_) } => Some((pane, bytes)),
            _ => None,
        }).collect();
        assert_eq!(events, [(id, vec![]), (id, b"hello".to_vec())]);
    }
}

#[test]
fn queued_paste_requires_a_live_target_and_an_unexpired_request() {
    let mut template = Profile::new("custom:t", "Template", "", &[]);
    let mut options = aster_core::layout_start::Options::default();
    options.params.insert("project".into(), "default".into());
    template.layout = Some(aster_core::session::ProfileLayout::Pane { profile: "local:a".into(), cwd: None, options: Box::new(options) });
    let shell = Profile::new("local:a", "Shell", "shell", &[]);
    for profiles in [vec![], vec![template, shell.clone()]] {
        let mut config = Config::default();
        config.terminal.profile = "custom:t".into();
        let mut app = App::new(config, profiles, true, None, Arc::new(|| {}));
        let (queued, reply) = background_paste("hello", u64::MAX);
        populate_window(&mut app, None, true, None, false, queued);
        assert!(reply.try_recv().unwrap().is_err());
        assert_eq!(app.tab_count(), 0);
    }
    let mut app = App::new(Config::default(), vec![shell], true, None, Arc::new(|| {}));
    let (queued, reply) = background_paste("hello", 0);
    populate_window(&mut app, None, true, None, false, queued);
    assert!(reply.try_recv().unwrap().is_err());
    assert_eq!(app.tab_count(), 0);
    let (queued, reply) = background_paste("one\ntwo", u64::MAX);
    populate_window(&mut app, None, true, None, false, queued);
    assert!(reply.try_recv().unwrap().is_ok());
    assert!(app.paste_confirm().is_some());
}

#[test]
fn serial_scan_failure_keeps_shells_and_reaches_the_dialog() {
    use std::io::ErrorKind;
    let denied = || Err(std::io::Error::from(ErrorKind::PermissionDenied));
    let mut profiles = vec![Profile::new("local:a", "Shell", "shell", &[])];
    profiles.extend(crate::serial::profiles(denied()));
    let mut app = App::new(Config::default(), profiles, true, None, Arc::new(|| {}));
    app.open_default_tab();
    assert_eq!(app.tab_count(), 1);
    assert!(matches!(serial_scan_result(1, 2, 3, denied()), StoreEvent::SerialPorts(1, 2, 3, Err(e)) if e.kind() == ErrorKind::PermissionDenied));
    let found = || Ok(vec![aster_serial::settings::PortInfo { name: "port".into(), description: "label".into() }]);
    assert_eq!(crate::serial::profiles(found())[0].id, "serial:port");
    assert!(matches!(serial_scan_result(1, 2, 4, found()), StoreEvent::SerialPorts(1, 2, 4, Ok(rows)) if rows == [("port".into(), "label".into())]));
}

fn routing_window(ids: Arc<std::sync::atomic::AtomicU64>) -> App {
    let mut template = Profile::new("custom:t", "Template", "", &[]);
    let mut options = aster_core::layout_start::Options::default();
    options.worktree = true;
    options.params.insert("branch".into(), "topic".into());
    options.params.insert("folder".into(), "repo".into());
    template.layout = Some(aster_core::session::ProfileLayout::Pane { profile: "local:a".into(), cwd: None, options: Box::new(options) });
    let mut app = App::new(Config::default(), vec![Profile::new("local:a", "Shell", "shell", &[]), template], true, None, Arc::new(|| {}));
    app.share_window_ids(ids, Arc::new(1.into()));
    app
}

#[test]
fn environment_reply_follows_move_only_for_current_generation() {
    let ids = Arc::new(1.into());
    let mut source = routing_window(Arc::clone(&ids));
    let mut dest = routing_window(ids);
    source.open_default_tab();
    let pane = source.cli_focused_id().unwrap();
    source.terminal(pane).unwrap().lock().feed(b"\x1b]133;A\x07");
    let reply = |generation| StoreEvent::EnvSet(1, pane, generation, Some(crate::environment_set::Prepared { command: "set".into(), reads: Vec::new() }));
    let mut events = [reply(0), reply(1), StoreEvent::EnvSet(1, pane, 0, None), reply(0)];
    assert!(source.move_live_pane(pane, &mut dest));
    drop(source);
    let mut writes = Vec::new();
    for (index, event) in events.iter_mut().enumerate() {
        if index == 3 { dest.terminal(pane).unwrap().lock().feed(b"\x1b]133;B\x07run\r\n\x1b]133;C\x07"); }
        event.follow_pane(|original, id| dest.terminal(id).map_or(original, |_| 2));
        let StoreEvent::EnvSet(2, id, generation, prepared) = event else { panic!() };
        if dest.env_target(*id, *generation) {
            if let Some(env) = prepared { writes.push(env.command.clone()); }
        }
    }
    assert_eq!(writes, ["set"]);
}

#[test]
fn a_late_program_clipboard_reply_follows_the_moved_pane() {
    let ids = Arc::new(1.into());
    let mut source = routing_window(Arc::clone(&ids));
    let mut dest = routing_window(ids);
    let mut config = Config::default();
    config.terminal.clipboard_read = aster_core::config::ClipboardRead::Allow;
    dest.set_config(config);
    source.open_default_tab();
    let pane = source.cli_focused_id().unwrap();
    let target = PasteTarget::ProgramClipboard { pane, generation: 0, selection: b'c', bell: false };
    let mut event = StoreEvent::TerminalClipboard(1, target, false, Err(std::io::ErrorKind::Other.into()));
    assert!(source.move_live_pane(pane, &mut dest));
    dest.take_effects();
    event.follow_pane(|original, id| dest.terminal(id).map_or(original, |_| 2));
    let StoreEvent::TerminalClipboard(id, target, ..) = event else { panic!() };
    let mut windows = HashMap::from([(1, source), (2, dest)]);
    windows.get_mut(&id).unwrap().on_event(target.event("hi".into()));
    let written = windows.get_mut(&2).unwrap().take_effects().into_iter().any(|e| matches!(e, Effect::Write { pane: p, bytes, .. } if p == pane && bytes == b"\x1b]52;c;aGk=\x1b\\"));
    assert!(written);
}

#[test]
fn a_late_file_view_opens_beside_the_moved_pane_it_came_from() {
    use aster_core::file_viewer::{Document, Source};
    let ids = Arc::new(1.into());
    let mut source = routing_window(Arc::clone(&ids));
    let mut dest = routing_window(ids);
    source.open_default_tab();
    let pane = source.cli_focused_id().unwrap();
    let document = Arc::new(Document::from_text("text".into(), false));
    let mut event = StoreEvent::FileViewer(1, Source::Local("a.txt".into()), Ok(document), None, None, Some(pane));
    assert!(source.move_live_pane(pane, &mut dest));
    drop(source);
    event.follow_pane(|original, id| dest.terminal(id).map_or(original, |_| 2));
    let StoreEvent::FileViewer(2, source, result, line, target, origin) = event else { panic!("the reply stayed with the closed window") };
    dest.file_view_from(source, result, line, target, origin);
    assert_eq!(dest.tab_count(), 2);
}

#[test]
fn layout_worktree_split_follows_pane_after_source_closes() {
    use aster_core::input::{Key, Mods};
    for ctrl in [true, false] {
        let ids = Arc::new(1.into());
        let mut source = routing_window(Arc::clone(&ids));
        let mut dest = routing_window(ids);
        source.open_default_tab();
        let pane = source.cli_focused_id().unwrap();
        source.run(aster_core::keymap::Action::ProfileSelector);
        for ch in "Template".chars() { source.on_event(Event::Char(ch)); }
        for ctrl in [ctrl, false] { source.on_event(Event::Key { key: Key::Enter, mods: Mods { ctrl, ..Mods::NONE }, pressed: true }); }
        let work = source.take_effects().into_iter().find_map(|e| if let Effect::LayoutWorktree(work) = e { Some(work) } else { None }).unwrap();
        let mut event = StoreEvent::LayoutWorktree(1, work, Ok("repo-topic".into()));
        assert!(source.move_live_pane(pane, &mut dest));
        drop(source);
        event.follow_pane(|original, id| dest.terminal(id).map_or(original, |_| 2));
        let StoreEvent::LayoutWorktree(id, work, result) = event else { panic!() };
        assert_eq!(id, if ctrl { 2 } else { 1 });
        if ctrl {
            dest.layout_worktree_ready(*work, result);
            assert_eq!(dest.tab_count(), 1);
            assert_eq!(dest.cli_panes().len(), 2);
            assert_ne!(dest.cli_focused_id(), Some(pane));
        }
    }
}

struct Listener {
    active: bool,
    trees: std::cell::Cell<usize>,
}

impl Window for Listener {
    const USES_PRIMARY_SELECTION: bool = false;
    fn accessibility_active(&self) -> bool { self.active }
    fn update_accessibility(&self, _: aster_core::accessibility::Tree) { self.trees.set(self.trees.get() + 1); }
    fn id(&self) -> WindowId { 1 }
    fn size(&self) -> (u32, u32) { unreachable!() }
    fn set_client_size(&self, _: u32, _: u32) { unreachable!() }
    fn restore_placement(&self, _: aster_platform::Placement) { unreachable!() }
    fn scale(&self) -> f32 { unreachable!() }
    fn request_redraw(&self) { unreachable!() }
    fn set_title(&self, _: &str) { unreachable!() }
    fn set_cursor(&self, _: aster_core::input::CursorIcon) { unreachable!() }
    fn begin_move(&self) { unreachable!() }
    fn minimize(&self) { unreachable!() }
    fn toggle_maximize(&self) { unreachable!() }
    fn is_maximized(&self) -> bool { unreachable!() }
    fn toggle_fullscreen(&self) { unreachable!() }
    fn is_fullscreen(&self) -> bool { unreachable!() }
    fn close(&self) { unreachable!() }
    fn activate(&self) { unreachable!() }
    fn open_window(&self, _: WindowOptions) { unreachable!() }
    fn placement(&self) -> aster_platform::Placement { unreachable!() }
    fn set_primary_selection(&self, _: &str) { unreachable!() }
    fn primary_selection_text(&self, _: PasteTarget) -> Option<String> { unreachable!() }
    fn terminal_clipboard(&self, _: bool, _: aster_platform::ClipboardReceiver) -> std::io::Result<()> { unreachable!() }
    fn set_clipboard_text(&self, _: &str) { unreachable!() }
    fn set_clipboard_html(&self, _: &str, _: &str) { unreachable!() }
    fn set_ime_area(&self, _: aster_gfx::render::Rect) { unreachable!() }
    fn is_dark_mode(&self) -> bool { unreachable!() }
    fn set_dark(&self, _: bool) { unreachable!() }
    fn set_timer(&self, _: u32) { unreachable!() }
    fn request_attention(&self) { unreachable!() }
    fn set_surface(&self, _: aster_core::config::Backdrop, _: f32) -> aster_platform::Surface { unreachable!() }
    fn set_visible(&self, _: bool) { unreachable!() }
    fn set_frame(&self, _: aster_core::config::WindowFrame) { unreachable!() }
    fn is_visible(&self) -> bool { unreachable!() }
    fn is_foreground(&self) -> bool { unreachable!() }
    fn dock(&self, _: Option<DockSpec>) { unreachable!() }
    fn set_global_hotkey(&self, _: Option<(aster_core::input::Key, aster_core::input::Mods)>, _: Box<dyn FnOnce(bool) + Send>) { unreachable!() }
    fn set_progress(&self, _: Option<aster_core::app::Progress>) { unreachable!() }
}

#[test]
fn the_accessibility_tree_is_built_only_for_a_listening_client() {
    let listening = Listener { active: true, trees: Default::default() };
    assert!(publish_accessibility(&listening, Default::default));
    assert_eq!(listening.trees.get(), 1);
    let idle = Listener { active: false, trees: Default::default() };
    assert!(!publish_accessibility(&idle, || panic!("the tree was built without a client")));
    assert_eq!(idle.trees.get(), 0);
}
