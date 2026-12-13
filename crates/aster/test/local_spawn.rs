use super::*;
use aster_core::{app::App, config::Config, keymap::Action, profile::Profile, session::SessionState};
use std::sync::atomic::AtomicUsize;

#[test]
fn no_ui_process_reads_and_closing_a_window_preserves_the_queued_save() {
    let (spawns, worker) = LocalSpawns::new().unwrap();
    let mut app = App::new(Config::default(), vec![Profile::new("local:a", "A", "a", &[])], true, None, Arc::new(|| {}));
    let ui = std::thread::current().id();
    let calls = Arc::new(AtomicUsize::new(0));
    let counter = calls.clone();
    let (entered, busy) = bounded(1);
    let (resume, gate) = bounded(1);
    app.set_folder_queue(spawns.folder_queue(move |pid| {
        if std::thread::current().id() == ui { counter.fetch_add(1, Ordering::SeqCst); return None; }
        assert_eq!(pid, 42);
        entered.send(()).unwrap();
        gate.recv_timeout(Duration::from_secs(5)).unwrap();
        Some("resolved".into())
    }, Arc::new(|| {})));
    app.open_default_tab();
    app.set_pane_pid(app.cli_focused_id().unwrap(), 42);
    app.session_checkpoint();
    assert!(busy.try_recv().is_err());
    let mut state = SessionState { windows: vec![app.snapshot()], ..Default::default() };
    busy.recv_timeout(Duration::from_secs(5)).unwrap();
    let (write_started, writing) = bounded(1);
    let (release, wait) = bounded(1);
    let (saved, read) = unbounded();
    let stopped = saved.clone();
    assert!(spawns.enqueue_save(move || {
        state.resolve_folders();
        write_started.send(()).unwrap();
        wait.recv_timeout(Duration::from_secs(5)).unwrap();
        saved.send(state.to_text()).unwrap();
    }));
    resume.send(()).unwrap();
    writing.recv_timeout(Duration::from_secs(5)).unwrap();
    app.woken();
    app.run(Action::CopyCurrentPath);
    app.run(Action::SplitRight);
    app.close_all();
    drop(app);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(spawns.enqueue_save(move || stopped.send("stop".into()).unwrap()));
    assert!(read.try_recv().is_err());
    release.send(()).unwrap();
    resume.send(()).unwrap();
    assert!(read.recv_timeout(Duration::from_secs(5)).unwrap().contains("resolved"));
    assert_eq!(read.recv_timeout(Duration::from_secs(5)).unwrap(), "stop");
    drop(spawns);
    worker.finish();
}

#[test]
fn old_completion_cannot_consume_replacement_after_move() {
    let (mut spawns, worker) = LocalSpawns::new().unwrap();
    let old = Pending::default();
    let key = (1, 7);
    let moved = (2, 7);
    let marker = old.cancelled.clone();
    spawns.pending.insert(key, old);
    spawns.move_pending(key, moved);
    let mut new = Pending::default();
    new.size = Some((100, 30));
    let current = new.cancelled.clone();
    spawns.pending.insert(moved, new);
    assert_eq!(marker.load(Ordering::Relaxed), CANCELLED);
    assert!(spawns.take_matching(moved, &marker).is_none());
    assert_eq!(spawns.take_matching(moved, &current).unwrap().size, Some((100, 30)));
    drop(spawns);
    worker.finish();
}
