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
    let (entered, busy) = unbounded();
    let (resume, gate) = bounded(1);
    app.set_folder_queue(spawns.folder_queue(move |pid| {
        if std::thread::current().id() == ui { counter.fetch_add(1, Ordering::SeqCst); return None; }
        assert_eq!(pid, 42);
        entered.send(()).unwrap();
        if gate.recv_timeout(Duration::from_secs(5)).is_err() { return None; }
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
    drop(resume);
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
fn cancelled_spawn_kills_and_waits_on_separate_workers() {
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
        key: (1, 1), terminal, clear: false, replay: None, size: (80, 5), notice: None, missing_folder: None, result: Some(Ok(spawned)),
        cancelled: Arc::new(AtomicU8::new(CANCELLED)), cleanup: spawns.cleanup.clone(), closing: spawns.closing.clone(),
    });
    drop(spawns);
    worker.finish();
    let id = order.recv().unwrap();
    assert_ne!(id, std::thread::current().id());
    assert_eq!(order.recv().unwrap(), id);
    let reaper = order.recv().unwrap();
    assert_ne!(reaper, id);
    assert_ne!(reaper, std::thread::current().id());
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
        spawns.rollback(*child, false);
        let (event, id) = order.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_ne!(id, std::thread::current().id());
        assert_eq!(event, "kill");
        let (event, reaper) = order.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(event, "wait");
        assert_ne!(reaper, id);
        assert_ne!(reaper, std::thread::current().id());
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

#[test]
fn failed_reattach_preserves_running_shell() {
    use crate::session::{OutputFlow, RawOutput, Session, Start};
    struct Attached(Sender<&'static str>);
    impl Pty for Attached {
        fn pid(&self) -> u32 { 42 }
        fn host_session_id(&self) -> Option<u64> { Some(12) }
        fn resize(&self, _: u16, _: u16) { self.0.send("resize").unwrap(); }
        fn detach(&self) { self.0.send("detach").unwrap(); }
        fn kill(&self) { self.0.send("kill").unwrap(); }
    }
    let (spawns, worker) = LocalSpawns::new().unwrap();
    let (events, order) = unbounded();
    for reattached in [true, false] {
        for failure in 0..3 {
            let spawned = Spawned {
                pty: Box::new(Attached(events.clone())), reader: Box::new(io::empty()), writer: Box::new(io::sink()), raw: None,
                wait: Box::new(|| panic!("host client")),
            };
            let terminal = Arc::new(aster_vt::FairMutex::new(Terminal::new(Size::new(80, 5), Default::default(), Arc::new(|_| {}))));
            let start = Start {
                log: crate::session_log::Log::new(None, Arc::new(|_, _, _| {})), log_job: None,
                flow: OutputFlow::new(|| {}), raw_output: RawOutput::default(), window: 1, pane: 2,
                downloads: Default::default(), exits: unbounded().0, notes: unbounded().0,
            };
            crate::worker::fail_after(failure);
            let (_, child) = Session::try_start(start, spawned, terminal).err().unwrap();
            assert_eq!(child.pty.host_session_id(), Some(12));
            spawns.rollback(*child, reattached);
            assert_eq!(order.recv_timeout(Duration::from_secs(5)).unwrap(), if reattached { "detach" } else { "kill" });
        }
    }
    drop(spawns);
    worker.finish();
    assert!(order.is_empty());
}

#[test]
fn blocked_cancelled_wait_does_not_hold_neighboring_closes() {
    struct Child;
    impl Pty for Child {
        fn pid(&self) -> u32 { 42 }
        fn resize(&self, _: u16, _: u16) {}
        fn kill(&self) {}
    }
    let (spawns, worker) = LocalSpawns::new().unwrap();
    let (events, order) = unbounded();
    let (unblock, blocked) = bounded(1);
    let waiting = events.clone();
    let spawned = Spawned {
        pty: Box::new(Child), reader: Box::new(io::empty()), writer: Box::new(io::sink()), raw: None,
        wait: Box::new(move || { waiting.send("waiting").unwrap(); let _ = blocked.recv(); Some(0) }),
    };
    let terminal = Arc::new(aster_vt::FairMutex::new(Terminal::new(Size::new(80, 5), Default::default(), Arc::new(|_| {}))));
    drop(Ready {
        key: (1, 1), terminal, clear: false, replay: None, size: (80, 5), notice: None, missing_folder: None, result: Some(Ok(spawned)),
        cancelled: Arc::new(AtomicU8::new(CANCELLED)), cleanup: spawns.cleanup.clone(), closing: spawns.closing.clone(),
    });
    assert_eq!(order.recv_timeout(Duration::from_secs(5)).unwrap(), "waiting");
    spawns.stop(active_session(events.clone()), true);
    spawns.stop(active_session(events), false);
    let first = order.recv_timeout(Duration::from_secs(5));
    let second = first.as_ref().ok().and_then(|_| order.recv_timeout(Duration::from_secs(5)).ok());
    unblock.send(()).unwrap();
    drop(spawns);
    worker.finish();
    assert_eq!(first.unwrap(), "detach");
    assert_eq!(second.unwrap(), "kill");
}

#[test]
fn full_save_survives_stuck_spawn() {
    let (spawns, worker) = LocalSpawns::new().unwrap();
    let (entered, busy) = bounded(1);
    let (resume, gate) = bounded(1);
    spawns.queue.send(Box::new(move || {
        entered.send(()).unwrap();
        let _ = gate.recv();
    })).unwrap();
    busy.recv().unwrap();
    let (events, order) = unbounded();
    let mut store = crate::session_store::Store::start(|_| Ok(()), |_, _| {}).unwrap();
    let saved = events.clone();
    assert!(store.full(&spawns, move || saved.send("save").unwrap()));
    spawns.stop(active_session(events), false);
    let first = order.recv_timeout(Duration::from_secs(3));
    let second = order.recv_timeout(Duration::from_secs(3));
    resume.send(()).unwrap();
    drop(store);
    drop(spawns);
    worker.finish();
    assert_eq!(first, Ok("save"));
    assert_eq!(second, Ok("kill"));
}

#[test]
fn restart_between_managed_attach_and_claim_preserves_shell() {
    struct Hosted(Sender<&'static str>);
    impl Pty for Hosted {
        fn pid(&self) -> u32 { 42 }
        fn resize(&self, _: u16, _: u16) {}
        fn host_session_id(&self) -> Option<u64> { Some(64) }
        fn detach(&self) { self.0.send("detach").unwrap(); }
        fn kill(&self) { self.0.send("kill").unwrap(); }
    }
    let (mut spawns, worker) = LocalSpawns::new().unwrap();
    let (events, order) = unbounded();
    let mut app = App::new(Config::default(), vec![Profile::new("one", "Shell", "shell", &[])], true, None, Arc::new(|| {}));
    app.open_default_tab();
    let pane = app.cli_focused_id().unwrap();
    let key = (1, pane);
    let mut revision = crate::restart::Revision::default();
    let layout = |app: &App| crate::restart::Layout(vec![(1, app.restart_panes(), app.session_checkpoint())], false);
    let old = revision.begin(layout(&app));
    let make = |resumed: bool, cancelled| Ready {
        key, terminal: app.terminal(pane).unwrap().clone(), clear: false, size: (80, 5), notice: None, missing_folder: None,
        replay: resumed.then(|| (Terminal::new(Size::new(80, 5), Default::default(), Arc::new(|_| {})), (80, 5))),
        result: Some(Ok(Spawned {
            pty: Box::new(Hosted(events.clone())), reader: Box::new(io::empty()), writer: Box::new(io::sink()), raw: None,
            wait: Box::new(|| panic!("host client")),
        })),
        cancelled, cleanup: spawns.cleanup.clone(), closing: spawns.closing.clone(),
    };
    let mut pending = Pending::default();
    pending.resuming = true;
    spawns.sender.send(make(true, pending.cancelled.clone())).unwrap();
    let unclaimed = make(true, Arc::new(AtomicU8::new(RESTARTING)));
    let fallback = make(false, Arc::new(AtomicU8::new(RESTARTING)));
    let closed = make(true, Arc::new(AtomicU8::new(CANCELLED)));
    spawns.pending.insert(key, pending);
    assert!(spawns.resuming());
    let mut ready = spawns.next().unwrap();
    ready.claim(&mut spawns, 1).unwrap();
    let child = ready.take().unwrap();
    drop(ready);
    assert!(!spawns.resuming());
    claim_host(&mut app, Some(pane), child.pty.host_session_id().unwrap());
    assert_eq!(revision.confirm(old, || layout(&app)), Some(false));
    let saved = revision.begin(layout(&app));
    assert_eq!(crate::pty_host::restore_ids(&[app.session_snapshot()]), [Some(64)]);
    assert_eq!(revision.confirm(saved, || layout(&app)), Some(true));
    assert!(revision.take_confirmed(1).contains(&pane));
    spawns.rollback(child, true);
    drop((unclaimed, fallback, closed));
    drop(spawns);
    worker.finish();
    assert_eq!(order.try_iter().collect::<Vec<_>>(), ["detach", "detach", "kill", "kill"]);
}

#[test]
fn locking_during_spawn_discards_keys_but_preserves_protocol_replies() {
    use crate::session::SessionInput::Keys;
    let (mut spawns, worker) = LocalSpawns::new().unwrap();
    let mut pending = Pending::default();
    let marker = pending.cancelled.clone();
    pending.push(Some(3), Keys(b"old\r".to_vec()));
    pending.push(None, Keys(b"reply".to_vec()));
    pending.push(Some(4), Keys(b"neighbor".to_vec()));
    pending.push(Some(3), Keys(b"paste".to_vec()));
    spawns.pending.insert((1, 7), pending);
    spawns.move_pending((1, 7), (2, 7));
    spawns.discard_input(3);
    let pending = spawns.pending((2, 7)).unwrap();
    assert_eq!(pending.input.len(), 2);
    pending.push(Some(3), Keys(b"new".to_vec()));
    let mut ready = spawns.take_matching((2, 7), &marker).unwrap();
    let bytes = ready.drain_input().map(|input| match input { Keys(bytes) => bytes, _ => panic!() }).collect::<Vec<_>>();
    assert_eq!(bytes, [b"reply".to_vec(), b"neighbor".to_vec(), b"new".to_vec()]);
    let mut pending = Pending::default();
    pending.push(Some(3), Keys(b"routed".to_vec()));
    pending.push(Some(7), Keys(b"local".to_vec()));
    pending.push(None, Keys(b"protocol".to_vec()));
    spawns.pending.insert((2, 7), pending);
    spawns.discard_input(7);
    let mut pending = spawns.take_pending((2, 7)).unwrap();
    assert!(matches!(pending.drain_input().collect::<Vec<_>>().as_slice(), [Keys(bytes)] if bytes == b"protocol"));
    drop(spawns);
    worker.finish();
}

#[test]
fn the_end_of_the_system_session_waits_for_the_queued_save() {
    use std::sync::mpsc::RecvTimeoutError;
    let (jobs, worker) = LocalSpawns::new().unwrap();
    let (release, held) = bounded::<()>(1);
    let saved = Arc::new(AtomicBool::new(false));
    let written = saved.clone();
    let (save, finished) = tracked(move || {
        held.recv().unwrap();
        written.store(true, Ordering::Release);
    });
    assert!(jobs.enqueue_save(save));
    assert_eq!(finished.recv_timeout(Duration::from_millis(300)), Err(RecvTimeoutError::Timeout));
    release.send(()).unwrap();
    assert_eq!(finished.recv_timeout(Duration::from_secs(5)), Err(RecvTimeoutError::Disconnected));
    assert!(saved.load(Ordering::Acquire));
    drop(jobs);
    worker.finish();
    let (refused, finished) = tracked(|| panic!());
    drop(refused);
    assert_eq!(finished.recv_timeout(Duration::from_secs(5)), Err(RecvTimeoutError::Disconnected));
}

#[test]
fn only_a_folder_that_is_absent_is_reported_missing() {
    let dir = crate::test_dir::TestDir::new("start-folder");
    let gone = dir.join("gone");
    assert_eq!(missing_folder(None), None);
    assert_eq!(missing_folder(Some(dir.join(".").as_path())), None);
    assert_eq!(missing_folder(Some(&gone)), Some(gone.to_string_lossy().into_owned()));
}
