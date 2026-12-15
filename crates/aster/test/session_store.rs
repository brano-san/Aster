use super::*;
use aster_core::{app::App, config::Config, keymap::Action, profile::Profile, session::WindowState};
use std::sync::atomic::{AtomicUsize, Ordering};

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
    let state = drag_state();
    persist(&path, &state).unwrap();
    assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    save(&path, state).unwrap();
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
