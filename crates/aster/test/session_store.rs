use super::*;
use aster_core::{app::App, config::Config, keymap::Action, profile::Profile, session::WindowState};
use std::sync::atomic::{AtomicUsize, Ordering};

#[test]
fn final_save_retries_after_queue_acceptance() {
    let (jobs, worker) = LocalSpawns::new().unwrap();
    let mut store = Store::start(|_| Ok(()), |_, _| {}).unwrap();
    let (events, order) = unbounded();
    let save = crate::restart::FinalSave::capture(None, drag_state);
    let writes = events.clone();
    assert!(store.full(&jobs, move || {
        save.commit(|state| {
            let mut first = true;
            save_with(state, |bytes| {
                writes.send(String::from_utf8(bytes.to_vec()).unwrap()).unwrap();
                if std::mem::take(&mut first) { Err(io::ErrorKind::WouldBlock.into()) } else { Ok(()) }
            }, |duration| assert_eq!(duration, Duration::from_millis(20)))
        }).unwrap();
        save.commit(|_| unreachable!()).unwrap();
    }));
    assert!(jobs.enqueue_save(move || events.send("stop".into()).unwrap()));
    drop(store);
    drop(jobs);
    worker.finish();
    let expected = drag_state().to_text();
    assert_eq!(order.try_iter().collect::<Vec<_>>(), [expected.clone(), expected, "stop".into()]);
}

#[test]
fn final_save_retry_is_bounded_and_skips_permanent_failures() {
    for (kind, expected) in [(io::ErrorKind::PermissionDenied, 1), (io::ErrorKind::Interrupted, 4)] {
        let mut attempts = 0;
        let mut total = Duration::ZERO;
        let result = retry_final(|| { attempts += 1; Err(kind.into()) }, |delay| total += delay);
        assert_eq!(result.unwrap_err().kind(), kind);
        assert_eq!(attempts, expected);
        assert!(total <= Duration::from_millis(300));
    }
}

#[test]
fn unsupported_session_survives_checkpoint_exit_and_restart() {
    for (restore, closed) in [(true, true), (false, true), (false, false)] {
        assert!(parse_startup(r#"{"version":2,"windows":[]}"#, restore, closed).is_none());
    }
    let mut state = drag_state();
    let root = &mut state.windows[0].tabs[0].root;
    let leaf = root.clone();
    for _ in 0..260 {
        *root = aster_core::session::NodeState::Split { vertical: false, ratio: 0.5, expanded: None,
            a: Box::new(leaf.clone()), b: Box::new(std::mem::replace(root, leaf.clone())) };
    }
    let path = crate::update_files::unique(&std::env::temp_dir(), ".json").unwrap();
    std::fs::write(&path, "{}").unwrap();
    assert!(persist(&path, &state).is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{}");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn failed_startup_read_preserves_previous_snapshot() {
    let dir = crate::update_files::unique(&std::env::temp_dir(), ".sessions").unwrap();
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("session.json");
    let original = drag_state().to_text();
    for bytes in [original.as_bytes(), b"{", &[255], br#"{"windows":[{"tabs":[{"root":{"kind":"future"},"focus":0}]}]}"#] {
        std::fs::write(&path, bytes).unwrap();
        let (destination, state) = load(path.clone(), true, true, |path| {
            if bytes == original.as_bytes() { Err(io::ErrorKind::WouldBlock.into()) } else { std::fs::read_to_string(path) }
        });
        assert_eq!(state, SessionState::default());
        assert!(destination.restart_path().is_none());
        assert!(destination.warning().is_some());
        persist(destination.path().unwrap(), &state).unwrap();
        save(destination.path().unwrap(), &mut drag_state()).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert_eq!(std::fs::read_to_string(destination.path().unwrap()).unwrap(), original);
    }
    for missing in [true, false] {
        if missing { std::fs::remove_file(&path).unwrap(); }
        let (target, _) = load(path.clone(), true, true, |p| std::fs::read_to_string(p));
        assert_eq!(target.restart_path(), Some(path.as_path()));
        persist(target.path().unwrap(), &drag_state()).unwrap();
    }
    std::fs::remove_dir_all(dir).unwrap();
}

fn drag_state() -> SessionState {
    let mut app = App::new(Config::default(), vec![Profile::new("local:a", "A", "a", &[])], true, None, Arc::new(|| {}));
    app.open_default_tab();
    app.run(Action::SplitRight);
    let mut window = app.session_checkpoint();
    let tab = window.tabs[0].clone();
    assert!(matches!(tab.root, aster_core::session::NodeState::Split { .. }));
    window.tabs.resize(25, tab);
    SessionState { windows: vec![window], ..Default::default() }
}

fn drag_bytes(queued: usize) -> usize {
    use aster_core::session::{NodeState, PaneState, TabState};
    queued * (size_of::<SessionState>() + size_of::<WindowState>() + 25 * size_of::<TabState>() + 50 * (size_of::<NodeState>() + size_of::<PaneState>()))
}

fn drag_step(mut state: SessionState, step: u32) -> SessionState {
    let aster_core::session::NodeState::Split { ratio, .. } = &mut state.windows[0].tabs[0].root else { unreachable!() };
    *ratio = step as f32 / 2000.0;
    state
}

#[test]
fn splitter_drag_coalesces_checkpoints_before_shutdown() {
    let (spawns, worker) = LocalSpawns::new().unwrap();
    let (started, ready) = bounded(1);
    let (resume, gate) = bounded(1);
    let (events, order) = unbounded();
    let state = drag_state();
    let writes = events.clone();
    let mut store = Store::start(move |s| {
        if s.windows.is_empty() {
            started.send(()).unwrap();
            gate.recv().unwrap();
        } else {
            assert_eq!(s, &drag_step(drag_state(), 1000));
            writes.send("latest").unwrap();
        }
        Ok(())
    }, |_, _| {}).unwrap();
    assert!(store.checkpoint(SessionState::default()));
    ready.recv_timeout(Duration::from_secs(5)).unwrap();
    for step in 1..=1000 {
        assert!(store.checkpoint(drag_step(state.clone(), step)));
    }
    let count = store.tx.len();
    assert_eq!(count, 1);
    assert_eq!(store.waiting.lock().unwrap().as_ref().unwrap().0, 1001);
    println!("pending={} structural_bytes={}", count, drag_bytes(count));
    let launch = events.clone();
    assert!(spawns.enqueue_save(move || launch.send("launch").unwrap()));
    assert_eq!(order.recv_timeout(Duration::from_secs(5)).unwrap(), "launch");
    let full = events.clone();
    assert!(store.full(&spawns, move || full.send("full").unwrap()));
    assert!(spawns.enqueue_save(move || events.send("stop").unwrap()));
    resume.send(()).unwrap();
    for event in ["latest", "full", "stop"] {
        assert_eq!(order.recv_timeout(Duration::from_secs(5)).unwrap(), event);
    }
    drop(spawns);
    drop(store);
    worker.finish();
}

#[test]
fn checkpoint_retries_unchanged_state_after_failed_write() {
    let (tx, rx) = unbounded();
    let mut store = Store::new(tx);
    let state = drag_state();
    assert!(store.checkpoint(state.clone()));
    let (events, replies) = unbounded();
    let file = std::env::temp_dir().join(format!("aster-{}-retry.json", std::process::id()));
    let target = file.clone();
    let worker = std::thread::spawn(move || {
        let calls = AtomicUsize::new(0);
        save_loop(rx, |s| {
            if calls.fetch_add(1, Ordering::SeqCst) == 0 { return Err(io::Error::other("replace")); }
            persist(&target, s)
        }, |id, error| events.send((id, error)).unwrap(), Duration::ZERO);
        calls.load(Ordering::SeqCst)
    });
    let (revision, error) = replies.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(store.confirm(revision, error).as_deref(), Some("replace"));
    assert!(store.confirm(revision, Some("twice".into())).is_none());
    assert!(store.pending);
    assert!(store.confirm(revision - 1, None).is_none());
    assert!(store.pending);
    assert!(store.checkpoint(state.clone()));
    assert_eq!(replies.recv_timeout(Duration::from_secs(5)).unwrap(), (revision, None));
    assert!(store.confirm(revision, None).is_none());
    assert!(!store.pending);
    assert!(store.checkpoint(state.clone()));
    drop(store);
    assert_eq!(worker.join().unwrap(), 2);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), state.to_text());
    std::fs::remove_file(file).unwrap();
}

#[test]
fn restart_waits_for_session_commit() {
    let (jobs, worker) = LocalSpawns::new().unwrap();
    let mut store = Store::start(|_| Ok(()), |_, _| {}).unwrap();
    let (done, results) = unbounded();
    for success in [false, true] {
        let (ready, wait) = bounded(1);
        let (send, receive) = bounded(1);
        let result = done.clone();
        assert!(store.full(&jobs, move || {
            ready.send(()).unwrap();
            result.send(restart(receive.recv().unwrap(), "current".into())).unwrap();
        }));
        wait.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(results.try_recv().is_err());
        send.send(if success { Ok(()) } else { Err(io::Error::other("replace")) }).unwrap();
        assert_eq!(results.recv_timeout(Duration::from_secs(5)).unwrap().is_ok(), success);
    }
    drop(store);
    drop(jobs);
    worker.finish();
}

#[test]
fn failed_install_removes_only_staged_file() {
    let target = std::env::temp_dir().join(format!("aster-stage-{}.json", std::process::id()));
    std::fs::write(&target, "old").unwrap();
    let mut staged = None;
    let result = aster_platform::atomic_file::replace::<crate::Native>(&target, b"new", None, |temp| {
        assert_eq!(std::fs::read(temp).unwrap(), b"new");
        staged = Some(temp.to_path_buf());
        Err(io::Error::other("install"))
    });
    assert!(result.is_err());
    assert!(!staged.unwrap().exists());
    assert_eq!(std::fs::read(&target).unwrap(), b"old");
    std::fs::remove_file(target).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn session_replace_keeps_private_mode() {
    use std::os::unix::fs::PermissionsExt;
    let path = std::env::temp_dir().join(format!("aster-session-private-{}.json", std::process::id()));
    let mut state = drag_state();
    persist(&path, &state).unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    save(&path, &mut state).unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn checkpoints_share_one_capture_per_interval_and_keep_the_trailing_change() {
    let apps: Vec<_> = (0..4).map(|_| {
        let mut app = App::new(Config::default(), vec![Profile::new("local:a", "A", "a", &[])], true, None, Arc::new(|| {}));
        for _ in 0..16 { app.open_default_tab(); }
        app
    }).collect();
    let (tx, _rx) = unbounded();
    let mut store = Store::new(tx);
    let mut snapshots = 0;
    let mut leaves = 0;
    let mut capture = |revision: usize| {
        snapshots += 1;
        let windows: Vec<_> = apps.iter().map(App::session_checkpoint).collect();
        leaves += windows.iter().map(|w| w.tabs.len()).sum::<usize>();
        assert!(store.checkpoint(SessionState { windows, recent: vec![revision.to_string()], ..Default::default() }));
    };
    let start = Instant::now();
    let mut schedule = Schedule::default();
    let mut revision = 0;
    for ms in 0..1000 {
        for _ in 0..if ms % 4 == 0 { 5 } else { 1 } {
            revision += 1;
            schedule.request();
        }
        if schedule.due(start + Duration::from_millis(ms)) { capture(revision); }
    }
    assert_eq!(schedule.deadline(), Some(start + Duration::from_secs(1)));
    assert!(schedule.due(start + Duration::from_secs(1)));
    capture(revision);
    assert_eq!(store.latest.as_ref().unwrap().recent, ["2000"]);
    assert_eq!(schedule.deadline(), None);
    assert!(!schedule.due(start + Duration::from_secs(2)));
    assert_eq!((snapshots, leaves), (11, 704));
    let bytes = leaves * size_of::<Profile>();
    eprintln!("checkpoint events=2000 snapshots={snapshots} leaves={leaves} profile_bytes={bytes}");
}

fn history_bytes(windows: &[WindowState]) -> usize {
    windows.iter().flat_map(WindowState::all_tabs).map(|tab| {
        let aster_core::session::NodeState::Pane(p) = &tab.root else { panic!() };
        p.buffer.iter().map(String::len).sum::<usize>()
    }).sum()
}

#[test]
fn startup_reads_only_requested_history_and_sends_only_host_ids() {
    let mut app = App::new(Config::default(), vec![Profile::new("local:a", "A", "a", &[])], true, None, Arc::new(|| {}));
    app.open_default_tab();
    let mut window = app.session_checkpoint();
    let tab = window.tabs[0].clone();
    window.closed.push(tab.clone());
    window.tabs.resize(64, tab);
    for (index, tab) in window.tabs.iter_mut().enumerate() {
        let aster_core::session::NodeState::Pane(p) = &mut tab.root else { panic!() };
        p.buffer = vec!["x".repeat(160); 1000];
        p.host_id = Some(index as u64 + 1);
    }
    let saved = SessionState { windows: vec![window], recent: vec!["profile".into()], recent_folders: vec!["home".into()] };
    let text = saved.to_text();
    let pending = parse_startup(&text, true, true).unwrap();
    let recent = parse_startup(&text, false, false).unwrap();
    let request = crate::pty_host::restore_ids(&pending.windows);
    let parsed = history_bytes(&recent.windows);
    eprintln!("restore panes=64 history_bytes={} recent_history_bytes={parsed} request_id_bytes={}", history_bytes(&pending.windows), request.len() * size_of::<Option<u64>>());
    assert_eq!(recent.recent, saved.recent);
    assert_eq!(recent.recent_folders, saved.recent_folders);
    assert_eq!(parsed, 0);
    assert!(recent.windows.is_empty());
    assert_eq!(request, (1..=64).map(Some).collect::<Vec<_>>());
    assert!(pending.to_text() == text);
    let closed = parse_startup(&text, false, true).unwrap();
    assert_eq!(closed.windows.len(), 1);
    assert!(closed.windows[0].tabs.is_empty());
    assert_eq!(closed.windows[0].closed, pending.windows[0].closed);
    assert_eq!(closed.recent, saved.recent);
    assert_eq!(parse_startup("{}", false, true), Some(SessionState::default()));
    assert!(parse_startup("{", false, false).is_none());
}

#[test]
fn full_save_barrier_clears_the_failed_checkpoint_deadline() {
    let (tx, rx) = unbounded();
    let mut store = Store::new(tx.clone());
    let (done, results) = unbounded();
    let worker = std::thread::spawn(move || {
        let first = std::cell::Cell::new(true);
        save_loop(rx, |_| if first.replace(false) { Err(io::Error::other("first")) } else { Ok(()) },
            |revision, error| done.send((revision, error)).unwrap(), Duration::from_secs(60));
    });
    let state = drag_state();
    assert!(store.checkpoint(state.clone()));
    assert_eq!(results.recv_timeout(Duration::from_secs(5)).unwrap(), (1, Some("first".into())));
    let barrier = || {
        let (ready, wait) = bounded(1);
        let (done, resume) = bounded(0);
        tx.send(Task::Barrier(ready, resume)).unwrap();
        wait.recv_timeout(Duration::from_secs(5)).unwrap();
        drop(done);
    };
    barrier();
    assert!(store.checkpoint(drag_step(state, 1)));
    barrier();
    drop(store);
    drop(tx);
    worker.join().unwrap();
    assert_eq!(results.try_recv().unwrap(), (2, None));
}

#[test]
fn superseded_failures_are_reported_once_until_a_success() {
    let (tx, rx) = unbounded();
    let mut store = Store::new(tx);
    let state = drag_state();
    let (release, gate) = bounded(1);
    let (started, writing) = bounded(1);
    let (results, replies) = unbounded();
    let worker = std::thread::spawn(move || {
        save_loop(rx, |_| {
            started.send(()).unwrap();
            gate.recv().unwrap()
        }, |id, error| results.send((id, error)).unwrap(), Duration::ZERO);
    });
    let wait = Duration::from_secs(5);
    assert!(store.checkpoint(state.clone()));
    let mut messages = Vec::new();
    for step in 1..=5 {
        writing.recv_timeout(wait).unwrap();
        if step < 5 { assert!(store.checkpoint(drag_step(state.clone(), step))); }
        release.send(if step == 3 || step == 5 { Ok(()) } else { Err(io::Error::other("write failed")) }).unwrap();
        let (revision, error) = replies.recv_timeout(wait).unwrap();
        assert_eq!(revision, u64::from(step));
        messages.push(store.confirm(revision, error).is_some());
        assert_eq!(store.pending, step != 5);
    }
    drop(store);
    worker.join().unwrap();
    assert_eq!(messages, [true, false, false, true, false]);
}

#[test]
fn partial_startup_and_unlock_collect_the_same_closed_tabs_in_order() {
    let mut saved = drag_state();
    let empty = saved.windows[0].clone();
    saved.windows = vec![empty.clone(); 4];
    for count in 0..=2 {
        if count > 0 {
            let window = &mut saved.windows[2 * count - 1];
            for index in 0..2 {
                let mut tab = empty.tabs[0].clone();
                tab.title = Some(format!("{count}-{index}"));
                window.closed.push(tab);
            }
        }
        let text = saved.to_text();
        let startup = parse_startup(&text, false, true).unwrap();
        let unlocked = closed_only(parse_startup(&text, true, true).unwrap().windows);
        assert_eq!(startup.windows, unlocked);
        assert_eq!(unlocked.len(), usize::from(count > 0));
        let titles: Vec<_> = unlocked.iter().flat_map(|w| w.closed.iter()).map(|tab| tab.title.as_deref().unwrap()).collect();
        assert_eq!(titles, ["1-0", "1-1", "2-0", "2-1"][..count * 2]);
    }
}

#[test]
fn last_tab_history_survives_restart() {
    let mut live = drag_state().windows.pop().unwrap();
    let closed = live.tabs.pop().unwrap();
    let history = WindowState { closed: vec![closed.clone()], ..Default::default() };
    assert!(saved_windows([history.clone()].into_iter(), false).is_empty());
    for with_live in [false, true] {
        let windows = saved_windows([history.clone()].into_iter().chain(with_live.then(|| live.clone())), true);
        let text = SessionState { windows, ..Default::default() }.to_text();
        for restore in [true, false] {
            let state = parse_startup(&text, restore, true).unwrap();
            assert_eq!(state.windows.len(), 1);
            assert_eq!(state.windows[0].has_layout(), with_live && restore);
            assert_eq!(serde_json::to_value(&state.windows[0].closed).unwrap(), serde_json::json!([closed]));
        }
    }
}

#[test]
fn disabling_closed_history_clears_pending_windows_with_layout() {
    let mut pending = drag_state().windows.pop().unwrap();
    pending.closed.push(pending.tabs[0].clone());
    assert!(saved_windows([pending].into_iter(), false)[0].closed.is_empty());
}

#[test]
fn retired_history_reaches_remaining_window_once() {
    let live = drag_state().windows.pop().unwrap();
    let mut retired = Retired::default();
    for index in 0..12 {
        let mut tab = live.tabs[0].clone();
        tab.title = Some(index.to_string());
        retired.retain(WindowState { closed: vec![tab], ..Default::default() });
    }
    for _ in 0..2 {
        let saved = saved_windows([live.clone()].into_iter().chain(retired.snapshot()), true);
        assert_eq!(saved[0].closed.len(), 10);
        assert_eq!(saved[0].closed[0].title.as_deref(), Some("2"));
    }
}

#[test]
fn startup_and_unlock_prioritize_active_history_over_background_tabs() {
    let mut state = drag_state();
    let mut window = state.windows.pop().unwrap();
    let make = |index: usize| {
        let mut tab = window.tabs[0].clone();
        tab.title = Some(index.to_string());
        tab
    };
    window.closed = (11..14).map(make).collect();
    window.workspaces.push(aster_core::session::WorkspaceState { closed: (0..11).map(make).collect(), ..Default::default() });
    state.windows.push(window.clone());
    state.windows.push(WindowState { closed: vec![window.closed[2].clone()], ..Default::default() });
    let text = state.to_text();
    let startup = parse_startup(&text, false, true).unwrap();
    let full = parse_startup(&text, true, true).unwrap();
    assert_eq!(full.windows.len(), 1);
    assert_eq!(full.windows[0].workspaces[0].closed.len(), 11);
    assert_eq!(closed_only(full.windows), startup.windows);
    let tabs = &startup.windows[0].closed;
    assert_eq!(tabs.len(), 10);
    assert_eq!(tabs[0].title.as_deref(), Some("5"));
    assert_eq!(tabs[9].title.as_deref(), Some("13"));
    let disabled = parse_startup(&text, true, false).unwrap();
    assert!(disabled.windows[0].workspaces[0].closed.is_empty());
    assert!(disabled.windows[0].closed.is_empty());
}

#[cfg(windows)]
#[test]
fn final_save_waits_for_a_reader_that_forbids_replacing_the_session_file() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = crate::test_dir::TestDir::new("held-session");
    let path = dir.join("session.json");
    std::fs::write(&path, "stale").unwrap();
    let mut reader = Some(std::fs::OpenOptions::new().read(true).share_mode(3).open(&path).unwrap());
    let mut pauses = 0;
    retry_final(|| aster_platform::atomic_file::write::<crate::Native>(&path, b"fresh"), |_| { reader.take(); pauses += 1; }).unwrap();
    assert_eq!((pauses, std::fs::read_to_string(&path).unwrap().as_str()), (1, "fresh"));
}

#[test]
fn only_the_first_process_owns_the_session_file() {
    let dir = crate::test_dir::TestDir::new("session-owner");
    let path = dir.join("session.json");
    let owner = claim(&path, |_| panic!()).unwrap().unwrap();
    let mut pauses = 0;
    assert!(claim(&path, |_| pauses += 1).unwrap().is_none());
    assert_eq!(pauses, 20);
    let mut leaving = Some(owner);
    assert!(claim(&path, |_| drop(leaving.take())).unwrap().is_some());
    assert!(!path.exists());
}

#[test]
fn a_process_without_the_session_file_neither_reads_nor_replaces_it() {
    let dir = crate::test_dir::TestDir::new("session-guest");
    let path = dir.join("session.json");
    let original = drag_state().to_text();
    std::fs::write(&path, &original).unwrap();
    let owner = claim(&path, |_| panic!()).unwrap().unwrap();
    let (destination, state) = open(path.clone(), true, true);
    assert_eq!(state, SessionState::default());
    assert!(destination.path().is_none() && destination.restart_path().is_none());
    assert!(destination.warning().is_some());
    drop(owner);
    assert!(destination.path().is_none() && destination.restart_path().is_none());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
}
