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

#[test]
fn cancelled_spawn_reaps_on_the_existing_cleanup_worker() {
    struct Child(Sender<std::thread::ThreadId>);
    impl Pty for Child {
        fn pid(&self) -> u32 { 42 }
        fn resize(&self, _: u16, _: u16) {}
        fn kill(&self) { self.0.send(std::thread::current().id()).unwrap(); }
    }
    let (spawns, worker) = LocalSpawns::new().unwrap();
    let (events, order) = unbounded();
    let ready = events.clone();
    spawns.cleanup.send(Box::new(move || ready.send(std::thread::current().id()).unwrap())).unwrap();
    let spawned = Spawned {
        pty: Box::new(Child(events.clone())), reader: Box::new(io::empty()), writer: Box::new(io::sink()), raw: None,
        wait: Box::new(move || { events.send(std::thread::current().id()).unwrap(); Some(0) }),
    };
    let terminal = Arc::new(aster_vt::FairMutex::new(Terminal::new(Size::new(80, 5), Default::default(), Arc::new(|_| {}))));
    drop(Ready {
        key: (1, 1), terminal, clear: false, replay: None, size: (80, 5), result: Some(Ok(spawned)),
        cancelled: Arc::new(AtomicU8::new(CANCELLED)), previous: None, cleanup: spawns.cleanup.clone(), closing: spawns.closing.clone(),
    });
    drop(spawns);
    worker.finish();
    let id = order.recv().unwrap();
    assert_ne!(id, std::thread::current().id());
    assert_eq!(order.try_iter().collect::<Vec<_>>(), [id, id]);
}

fn active_session(events: Sender<&'static str>) -> crate::session::Session {
    use crate::session::{OutputFlow, RawOutput, Session, Start};
    struct Active(Sender<&'static str>);
    impl Pty for Active {
        fn pid(&self) -> u32 { 23 }
        fn resize(&self, _: u16, _: u16) {}
        fn host_session_id(&self) -> Option<u64> { Some(12) }
        fn detach(&self) { self.0.send("detach").unwrap(); }
        fn kill(&self) { self.0.send("kill").unwrap(); }
    }
    let spawned = Spawned {
        pty: Box::new(Active(events)), reader: Box::new(io::empty()), writer: Box::new(io::sink()), raw: None,
        wait: Box::new(|| Some(0)),
    };
    let terminal = Arc::new(aster_vt::FairMutex::new(Terminal::new(Size::new(80, 5), Default::default(), Arc::new(|_| {}))));
    Session::try_start(Start {
        log: crate::session_log::Log::new(None, Arc::new(|_, _, _| {})), log_job: None,
        flow: OutputFlow::new(|| {}), raw_output: RawOutput::default(), window: 1, pane: 1,
        downloads: Default::default(), exits: unbounded().0, notes: unbounded().0,
    }, spawned, terminal).ok().unwrap()
}

#[test]
fn close_and_detach_bypass_a_blocked_launch_but_follow_the_final_save() {
    let (spawns, worker) = LocalSpawns::new().unwrap();
    let (entered, busy) = bounded(1);
    let (resume, gate) = bounded(1);
    spawns.queue.send(Box::new(move || {
        entered.send(()).unwrap();
        gate.recv().unwrap();
    })).unwrap();
    busy.recv_timeout(Duration::from_secs(5)).unwrap();
    let (events, order) = unbounded();
    spawns.stop(active_session(events.clone()), false);
    spawns.stop(active_session(events.clone()), true);
    for expected in ["kill", "detach"] {
        assert_eq!(order.recv_timeout(Duration::from_secs(5)).unwrap(), expected);
    }
    let saved = events.clone();
    assert!(spawns.enqueue_save(move || saved.send("save").unwrap()));
    spawns.stop(active_session(events.clone()), true);
    spawns.stop(active_session(events), false);
    drop(spawns);
    resume.send(()).unwrap();
    worker.finish();
    assert_eq!(order.try_iter().collect::<Vec<_>>(), ["save", "detach", "kill"]);
}

#[test]
fn partial_session_start_rolls_back_each_worker() {
    use crate::session::{OutputFlow, RawOutput, Session, Start};
    struct Child(Sender<(&'static str, std::thread::ThreadId)>);
    impl Pty for Child {
        fn pid(&self) -> u32 { 42 }
        fn resize(&self, _: u16, _: u16) {}
        fn kill(&self) { self.0.send(("kill", std::thread::current().id())).unwrap(); }
    }
    let (spawns, worker) = LocalSpawns::new().unwrap();
    let (events, order) = unbounded();
    let (neighbor, activity) = unbounded();
    let live = active_session(neighbor);
    for failure in 0..3 {
        let waited = events.clone();
        let spawned = Spawned {
            pty: Box::new(Child(events.clone())), reader: Box::new(io::empty()), writer: Box::new(io::sink()), raw: None,
            wait: Box::new(move || { waited.send(("wait", std::thread::current().id())).unwrap(); Some(0) }),
        };
        let terminal = Arc::new(aster_vt::FairMutex::new(Terminal::new(Size::new(80, 5), Default::default(), Arc::new(|_| {}))));
        let (exits, ended) = unbounded();
        let start = Start {
            log: crate::session_log::Log::new(None, Arc::new(|_, _, _| {})), log_job: None,
            flow: OutputFlow::new(|| {}), raw_output: RawOutput::default(), window: 1, pane: 2,
            downloads: Default::default(), exits, notes: unbounded().0,
        };
        crate::worker::fail_after(failure);
        let (_, child) = Session::try_start(start, spawned, terminal).err().unwrap();
        spawns.rollback(*child);
        let (event, id) = order.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_ne!(id, std::thread::current().id());
        assert_eq!(event, "kill");
        assert_eq!(order.recv_timeout(Duration::from_secs(5)).unwrap(), ("wait", id));
        assert!(ended.recv().is_err());
        assert!(activity.is_empty());
    }
    let (tx, _rx) = unbounded();
    let next = active_session(tx);
    assert_ne!(next.id(), live.id());
    spawns.stop(live, false);
    assert_eq!(activity.recv_timeout(Duration::from_secs(5)).unwrap(), "kill");
    drop(spawns);
    worker.finish();
}
