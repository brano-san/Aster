use super::fake::{Fake, Screen, Shell};
use super::*;
use crate::test_dir::TestDir;
use std::time::{Duration, Instant};

struct Running(Option<Workers>);

impl Drop for Running {
    fn drop(&mut self) {
        if let Some((vault, extensions, local, history, _publication, images)) = self.0.take() {
            images.finish();
            let _ = history.join();
            local.finish();
            drop((extensions, vault));
        }
    }
}

struct Bench {
    handler: Handler<Fake>,
    _workers: Running,
    shell: Arc<Shell>,
    dir: TestDir,
}

impl Bench {
    fn new() -> Self { Self::start(false, None) }

    fn start(locked: bool, session: Option<&str>) -> Self { Self::configured(Config::default(), locked, session) }

    fn configured(config: Config, locked: bool, session: Option<&str>) -> Self {
        let dir = TestDir::new("handler");
        if let Some(text) = session { std::fs::write(dir.join("session.json"), text).unwrap(); }
        let shell = Shell::install();
        std::fs::write(dir.join("config.toml"), Config::default().to_text()).unwrap();
        let startup = crate::crash::ExtensionStartup::new(true, false);
        let (handler, workers) = Handler::new(Some(dir.as_path()), config, Idle, locked, false, startup, || {}).unwrap();
        Self { handler, _workers: Running(Some(workers)), shell, dir }
    }

    fn open(&mut self, id: WindowId) -> Screen {
        let window = Screen::new(id);
        self.handler.created(&window, false);
        window
    }

    fn pane(&self, window: &Screen) -> PaneId { self.handler.windows[&window.id].app.cli_focused_id().unwrap() }

    fn turn(&mut self, windows: &[&Screen]) {
        self.handler.before_wake();
        for window in windows {
            if self.handler.windows.contains_key(&window.id) { self.handler.woken(window); }
        }
    }

    fn settle(&mut self, windows: &[&Screen], done: impl Fn(&Handler<Fake>) -> bool) {
        let limit = Instant::now() + Duration::from_secs(10);
        while !done(&self.handler) {
            assert!(Instant::now() < limit, "the expected state never came");
            self.turn(windows);
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn start_shell(&mut self, window: &Screen) -> PaneId {
        self.handler.redraw(window);
        let key = (window.id, self.pane(window));
        self.settle(&[window], |handler| handler.sessions.contains_key(&key));
        key.1
    }

    fn finish_settings_work(&mut self) {
        for _ in 0..3 {
            let (done, wait) = crossbeam_channel::bounded(1);
            assert!(self.handler.secrets.sync_config(move |_| { let _ = done.send(()); None }));
            wait.recv_timeout(Duration::from_secs(10)).unwrap();
            self.handler.drain_store();
        }
    }

    fn finish_saves(&self) {
        let (done, wait) = crossbeam_channel::bounded(1);
        assert!(self.handler.local_spawns.enqueue_save(move || { let _ = done.send(()); }));
        wait.recv_timeout(Duration::from_secs(10)).unwrap();
    }

    fn finish_checkpoints(&mut self) {
        let (done, wait) = crossbeam_channel::bounded(1);
        let done = move || { let _ = done.send(()); };
        assert!(match &mut self.handler.checkpoint {
            Some(store) => store.full(&self.handler.local_spawns, done),
            None => self.handler.local_spawns.enqueue_save(done),
        });
        wait.recv_timeout(Duration::from_secs(10)).unwrap();
    }

    fn lose_checkpoint_thread(&mut self) {
        self.finish_checkpoints();
        let (alive, lost) = crossbeam_channel::bounded::<()>(0);
        let mut store = crate::session_store::Store::start(move |_| { let _ = &alive; std::panic::resume_unwind(Box::new(())) }, |_, _| {}).unwrap();
        assert!(store.checkpoint(SessionState::default()));
        assert!(lost.recv_timeout(Duration::from_secs(10)).is_err_and(|error| error.is_disconnected()));
        std::thread::sleep(Duration::from_millis(20));
        assert!(!store.checkpoint(SessionState { recent: vec!["local:a".into()], ..Default::default() }));
        self.handler.checkpoint = Some(store);
    }

    fn app(&mut self, window: &Screen) -> &mut App { &mut self.handler.windows.get_mut(&window.id).unwrap().app }

    fn close(&mut self, window: &Screen) {
        self.app(window).run(aster_core::keymap::Action::CloseWindow);
        self.handler.effects_ready(window);
        assert!(window.closed());
    }

    fn saved_tabs(&self) -> Vec<usize> {
        self.finish_saves();
        self.session().windows.iter().map(|window| window.tabs.len()).collect()
    }

    fn file(&self) -> String { std::fs::read_to_string(self.dir.join("config.toml")).unwrap() }
    fn saved_lines(&self) -> usize { Config::parse(&self.file()).unwrap().terminal.scrollback_lines }
    fn session(&self) -> SessionState { serde_json::from_str(&std::fs::read_to_string(self.dir.join("session.json")).unwrap()).unwrap() }
}

fn two_windows() -> String {
    let mut bench = Bench::new();
    let (first, second) = (bench.open(1), bench.open(2));
    bench.app(&second).open_default_tab();
    bench.handler.event(&first, Event::SessionEnding);
    assert_eq!(bench.saved_tabs(), [1, 2]);
    std::fs::read_to_string(bench.dir.join("session.json")).unwrap()
}

fn lines(count: usize) -> Config {
    let mut config = Config::default();
    config.terminal.scrollback_lines = count;
    config
}

fn wait_for(done: impl Fn() -> bool) {
    let limit = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < limit, "the expected state never came");
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn a_starting_shell_and_its_early_input_follow_a_moved_pane() {
    let mut bench = Bench::new();
    let (first, second) = (bench.open(1), bench.open(2));
    let shell = bench.shell.clone();
    let gate = shell.gate.lock().unwrap();
    bench.handler.redraw(&first);
    let pane = bench.pane(&first);
    bench.handler.effect(&first, Effect::Write { pane, origin: Some(pane), bytes: b"early".to_vec() });
    bench.handler.effect(&first, Effect::MovePaneWindow { pane, target: Some(2), point: None });
    assert!(bench.handler.sessions.is_empty());
    drop(gate);
    bench.settle(&[&first, &second], |handler| handler.sessions.contains_key(&(2, pane)));
    assert!(!bench.handler.sessions.contains_key(&(1, pane)));
    wait_for(|| shell.typed() == "early");
    bench.handler.destroyed(&first);
    assert!(bench.handler.sessions.contains_key(&(2, pane)));
    bench.handler.destroyed(&second);
    assert!(bench.handler.sessions.is_empty());
    wait_for(|| shell.alive() == 0);
}

#[test]
fn a_shell_that_exits_closes_its_pane() {
    let mut bench = Bench::new();
    let window = bench.open(1);
    let pane = bench.start_shell(&window);
    bench.shell.exit();
    bench.settle(&[&window], |handler| handler.sessions.is_empty());
    assert!(bench.handler.windows[&1].app.terminal(pane).is_none());
}

#[test]
fn restart_checks_the_settings_saves_the_session_and_closes_every_window() {
    let mut bench = Bench::new();
    let (first, second) = (bench.open(1), bench.open(2));
    bench.handler.effect(&first, Effect::Restart);
    assert!(!bench.handler.phase.restarting());
    let limit = Instant::now() + Duration::from_secs(10);
    while !bench.handler.phase.restarting() {
        assert!(Instant::now() < limit);
        if bench.handler.extension_actions.is_empty() {
            let actions = &mut bench.handler.extension_actions;
            crate::extension_actions::Source::default().push(aster_core::extensions::Action::Notify("late".into()), false, |source| actions.push("id".into(), source)).unwrap();
        }
        bench.handler.before_wake();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(!bench.handler.extension_actions.is_empty());
    assert!(!first.closed() && !second.closed());
    bench.turn(&[&first, &second]);
    assert!(first.closed() && second.closed());
    assert_eq!(bench.session().windows.len(), 2);
}

#[test]
fn restart_with_unsaved_settings_is_refused() {
    let mut bench = Bench::new();
    let window = bench.open(1);
    let mut changed = Config::default();
    changed.appearance.software_rendering = !changed.appearance.software_rendering;
    std::fs::write(bench.dir.join("config.toml"), changed.to_text()).unwrap();
    bench.handler.effect(&window, Effect::Restart);
    bench.finish_settings_work();
    bench.turn(&[&window]);
    assert!(bench.handler.phase.running() && !window.closed());
    assert!(bench.handler.admit_restart(Restart::Settings(1)));
}

#[test]
fn a_tab_opened_after_the_restart_save_is_saved_again() {
    let mut bench = Bench::new();
    let window = bench.open(1);
    bench.handler.prepare_restart_session(Restart::Settings(1), crate::update::running_exe().unwrap());
    wait_for(|| bench.dir.join("session.json").exists());
    bench.handler.windows.get_mut(&1).unwrap().app.open_default_tab();
    bench.settle(&[&window], |handler| handler.phase.restarting());
    assert_eq!(bench.session().windows[0].tabs.len(), 2);
}

#[test]
fn closing_the_last_window_saves_its_tabs_and_stops_its_shell() {
    let mut bench = Bench::new();
    let window = bench.open(1);
    bench.start_shell(&window);
    bench.handler.event(&window, Event::SessionEnding);
    assert!(!bench.handler.windows_open() && window.closed());
    bench.handler.destroyed(&window);
    assert!(bench.handler.windows.is_empty() && bench.handler.sessions.is_empty() && !bench.handler.exiting);
    wait_for(|| bench.dir.join("session.json").exists() && bench.shell.alive() == 0);
    assert_eq!(bench.session().windows[0].tabs.len(), 1);
}

#[test]
fn closing_the_last_window_without_the_checkpoint_thread_saves_its_tabs_at_once() {
    let mut bench = Bench::new();
    let window = bench.open(1);
    bench.lose_checkpoint_thread();
    bench.close(&window);
    assert_eq!(bench.saved_tabs(), [1]);
    bench.handler.destroyed(&window);
    assert_eq!(bench.saved_tabs(), [1]);
}

#[test]
fn a_session_that_ends_without_the_checkpoint_thread_is_saved_in_full() {
    let mut bench = Bench::start(false, Some("{}"));
    let (first, second) = (bench.open(1), bench.open(2));
    bench.app(&second).open_default_tab();
    bench.lose_checkpoint_thread();
    for window in [&first, &second] { bench.handler.event(window, Event::SessionEnding); }
    assert_eq!(bench.saved_tabs(), [1, 2]);
    for window in [&first, &second] {
        bench.handler.destroyed(window);
        assert_eq!(bench.saved_tabs(), [1, 2]);
    }
}

#[test]
fn the_final_save_survives_the_loss_of_the_save_thread() {
    let mut bench = Bench::start(false, Some("{}"));
    let window = bench.open(1);
    assert!(bench.handler.local_spawns.enqueue_save(|| std::panic::resume_unwind(Box::new(()))));
    std::thread::sleep(Duration::from_millis(300));
    bench.handler.event(&window, Event::SessionEnding);
    bench.handler.destroyed(&window);
    assert_eq!(bench.saved_tabs(), [1]);
}

#[test]
fn a_quit_cancelled_without_the_checkpoint_thread_does_not_freeze_the_session() {
    let mut bench = Bench::new();
    let (first, second) = (bench.open(1), bench.open(2));
    bench.lose_checkpoint_thread();
    bench.handler.quitting(true);
    bench.handler.quitting(false);
    bench.close(&first);
    bench.handler.destroyed(&first);
    bench.app(&second).open_default_tab();
    bench.close(&second);
    bench.handler.destroyed(&second);
    assert_eq!(bench.saved_tabs(), [2]);
}

#[test]
fn nothing_replaces_the_session_between_the_close_of_the_last_window_and_its_end() {
    for lost in [false, true] {
        let mut bench = Bench::new();
        let window = bench.open(1);
        bench.handler.config.terminal.persistent_sessions = true;
        if lost { bench.lose_checkpoint_thread(); }
        bench.close(&window);
        assert_eq!(bench.saved_tabs(), [1]);
        bench.handler.checkpoint_session();
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(bench.saved_tabs(), [1]);
        bench.handler.prepare_restart_session(Restart::Settings(1), crate::update::running_exe().unwrap());
        assert_eq!(bench.saved_tabs(), [1]);
        bench.handler.destroyed(&window);
        assert_eq!(bench.saved_tabs(), [1]);
    }
}

#[test]
fn a_window_opened_while_the_last_one_closes_is_saved_when_it_closes() {
    let mut bench = Bench::new();
    let (first, second) = (bench.open(1), Screen::new(2));
    bench.handler.config.terminal.persistent_sessions = true;
    bench.handler.effect(&first, Effect::NewWindow);
    bench.close(&first);
    assert_eq!(bench.saved_tabs(), [1]);
    bench.handler.checkpoint_session();
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(bench.saved_tabs(), [1]);
    bench.handler.created_for(&second, false, Some(1));
    bench.handler.destroyed(&first);
    bench.app(&second).open_default_tab();
    bench.close(&second);
    bench.handler.destroyed(&second);
    assert_eq!(bench.saved_tabs(), [2]);
}

#[test]
fn a_restart_without_the_config_password_leaves_the_session_alone() {
    let saved = two_windows();
    for skip in [false, true] {
        let mut bench = Bench::start(true, Some(&saved));
        let window = bench.open(1);
        if skip { bench.handler.effect(&window, Effect::CancelConfigUnlock); }
        bench.handler.prepare_restart_session(Restart::Settings(1), crate::update::running_exe().unwrap());
        bench.finish_saves();
        assert_eq!(std::fs::read_to_string(bench.dir.join("session.json")).unwrap(), saved);
    }
}

#[test]
fn windows_closed_at_once_are_all_saved() {
    for persistent in [false, true] {
        let mut bench = Bench::start(false, Some("{}"));
        bench.handler.config.terminal.persistent_sessions = persistent;
        let (first, second) = (bench.open(1), bench.open(2));
        bench.app(&second).open_default_tab();
        for window in [&first, &second] { bench.close(window); }
        assert_eq!(bench.saved_tabs(), [1, 2]);
        for window in [&first, &second] {
            bench.handler.destroyed(window);
            assert_eq!(bench.saved_tabs(), [1, 2]);
        }
    }
}

#[test]
fn windows_closed_at_once_are_saved_when_the_first_is_gone_before_the_last_closes() {
    let mut bench = Bench::new();
    let windows = [1, 2, 3].map(|id| bench.open(id));
    bench.close(&windows[0]);
    bench.close(&windows[1]);
    bench.handler.destroyed(&windows[0]);
    bench.close(&windows[2]);
    assert_eq!(bench.saved_tabs(), [1, 1, 1]);
}

#[test]
fn the_first_checkpoint_follows_a_full_save_that_is_still_queued() {
    let mut bench = Bench::new();
    bench.handler.config.terminal.persistent_sessions = true;
    let first = bench.open(1);
    let (release, held) = crossbeam_channel::bounded::<()>(0);
    assert!(bench.handler.local_spawns.enqueue_save(move || { let _ = held.recv(); }));
    bench.close(&first);
    let second = bench.open(2);
    bench.app(&second).open_default_tab();
    bench.handler.destroyed(&first);
    std::thread::sleep(Duration::from_millis(200));
    drop(release);
    bench.finish_checkpoints();
    assert_eq!(bench.saved_tabs(), [2]);
}

#[test]
fn a_restart_during_the_exit_question_saves_what_was_opened_since() {
    let mut bench = Bench::new();
    let (first, second, third) = (bench.open(1), bench.open(2), Screen::new(3));
    bench.handler.quitting(true);
    assert_eq!(bench.saved_tabs(), [1, 1]);
    bench.app(&second).open_default_tab();
    bench.handler.effect(&second, Effect::NewWindow);
    bench.handler.created_for(&third, false, Some(1));
    bench.handler.prepare_restart_session(Restart::Settings(2), crate::update::running_exe().unwrap());
    bench.settle(&[&first, &second, &third], |handler| handler.phase.restarting());
    assert_eq!(bench.saved_tabs(), [1, 2, 1]);
}

#[test]
fn tabs_opened_during_the_exit_question_are_saved_with_the_windows_closed_before() {
    let mut bench = Bench::new();
    let (first, second) = (bench.open(1), bench.open(2));
    bench.handler.quitting(true);
    bench.close(&first);
    bench.handler.destroyed(&first);
    bench.app(&second).open_default_tab();
    bench.close(&second);
    bench.handler.destroyed(&second);
    assert_eq!(bench.saved_tabs(), [1, 2]);
}

#[test]
fn closed_tabs_survive_a_start_with_a_broken_config() {
    let mut config = Config::default();
    config.terminal.remember_closed_tabs = true;
    let saved = {
        let mut bench = Bench::start(false, None);
        bench.handler.apply_config(config);
        let window = bench.open(1);
        bench.app(&window).open_default_tab();
        bench.app(&window).run(aster_core::keymap::Action::CloseTab);
        bench.close(&window);
        assert_eq!(bench.saved_tabs(), [1]);
        assert_eq!(bench.session().windows[0].closed.len(), 1);
        std::fs::read_to_string(bench.dir.join("session.json")).unwrap()
    };
    let folder = TestDir::new("broken");
    let path = folder.join("config.toml");
    std::fs::write(&path, "terminal = [").unwrap();
    let loaded = crate::load_config(&path);
    assert!(loaded.error.is_some());
    let mut bench = Bench::configured(loaded.config, false, Some(&saved));
    let window = bench.open(1);
    bench.close(&window);
    assert_eq!(bench.saved_tabs(), [1]);
    assert_eq!(bench.session().windows[0].closed.len(), 1);
}

#[derive(Default)]
struct Expected {
    open: std::collections::BTreeMap<WindowId, usize>,
    closing: std::collections::BTreeSet<WindowId>,
    together: std::collections::BTreeMap<WindowId, usize>,
    exit: bool,
    file: Vec<usize>,
}

impl Expected {
    fn write(&mut self) {
        let mut found = if self.exit || self.open.is_empty() { self.together.clone() } else { Default::default() };
        found.extend(&self.open);
        self.file = found.into_values().collect();
    }

    fn close(&mut self, id: WindowId) {
        self.together.insert(id, self.open.remove(&id).unwrap());
        self.closing.insert(id);
        if self.open.is_empty() {
            self.write();
            self.together.clear();
        }
    }

    fn settle(&mut self) {
        self.exit &= !self.open.is_empty() || !self.closing.is_empty();
        if !self.exit && self.closing.is_empty() { self.together.clear(); }
    }
}

struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) as usize % sides
    }

    fn pick<'a>(&mut self, ids: impl Iterator<Item = &'a WindowId>) -> Option<WindowId> {
        let ids: Vec<_> = ids.copied().collect();
        (!ids.is_empty()).then(|| ids[self.roll(ids.len())])
    }
}

fn close_in_random_order(seed: u64) {
    let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    let mut bench = Bench::new();
    let persistent = dice.roll(2) == 0;
    bench.handler.config.terminal.persistent_sessions = persistent;
    let mut windows: HashMap<WindowId, Screen> = HashMap::new();
    let (mut model, mut lost, mut steps, mut last) = (Expected::default(), false, Vec::new(), false);
    while !last && steps.len() < 30 {
        let mut checkpoint = false;
        match dice.roll(24) {
            0..=4 if model.open.len() < 4 => {
                let id = windows.len() as WindowId + 1;
                windows.insert(id, bench.open(id));
                model.open.insert(id, 1);
                steps.push(format!("open {id}"));
            }
            5..=7 => if let Some(id) = dice.pick(model.open.keys()) {
                bench.app(&windows[&id]).open_default_tab();
                bench.handler.effects_ready(&windows[&id]);
                *model.open.get_mut(&id).unwrap() += 1;
                steps.push(format!("tab {id}"));
            },
            8..=11 => if let Some(id) = dice.pick(model.open.keys()) {
                bench.close(&windows[&id]);
                model.close(id);
                steps.push(format!("close {id}"));
            },
            12 => while let Some(id) = dice.pick(model.open.keys()) {
                bench.close(&windows[&id]);
                model.close(id);
                steps.push(format!("close all {id}"));
            },
            13..=16 => if let Some(id) = dice.pick(model.closing.iter()) {
                bench.handler.destroyed(&windows[&id]);
                model.closing.remove(&id);
                model.settle();
                checkpoint = true;
                steps.push(format!("destroyed {id}"));
            },
            17 => if !model.open.is_empty() {
                bench.handler.quitting(true);
                if !std::mem::replace(&mut model.exit, true) { model.write(); }
                steps.push("exit".into());
            },
            18 => {
                bench.handler.quitting(false);
                model.exit = false;
                model.settle();
                steps.push("cancel".into());
            }
            19 => {
                bench.handler.checkpoint_session();
                checkpoint = true;
                steps.push("checkpoint".into());
            }
            20 => {
                bench.lose_checkpoint_thread();
                lost = true;
                steps.push("lose the thread".into());
            }
            21 => if let Some(id) = dice.pick(model.open.keys()) {
                bench.handler.event(&windows[&id], Event::SessionEnding);
                while let Some(id) = dice.pick(model.open.keys()) { model.close(id); }
                steps.push(format!("session ends {id}"));
            },
            22 if steps.len() > 8 => {
                bench.handler.prepare_restart_session(Restart::Settings(1), crate::update::running_exe().unwrap());
                let live: Vec<_> = model.open.keys().chain(&model.closing).map(|id| &windows[id]).collect();
                bench.settle(&live, |handler| handler.phase.restarting());
                if !model.open.is_empty() { model.write(); }
                last = true;
                steps.push("restart".into());
            }
            23 if steps.len() > 8 => {
                bench.handler.quit_for_installation();
                while let Some(id) = dice.pick(model.open.keys()) { model.close(id); }
                last = true;
                steps.push("uninstall".into());
            }
            _ => {}
        }
        if checkpoint && persistent && !model.open.is_empty() && !std::mem::take(&mut lost) { model.write(); }
        if last {
            for id in model.open.keys().chain(&model.closing) { bench.handler.destroyed(&windows[id]); }
        }
        if last || dice.roll(3) > 0 {
            bench.finish_checkpoints();
            let file = bench.dir.join("session.json");
            let found = if file.exists() { bench.saved_tabs() } else { Vec::new() };
            assert_eq!(found, model.file, "seed {seed}, persistent {persistent}: {steps:?}");
        }
    }
}

#[test]
fn the_saved_session_matches_the_windows_closed_together_in_any_order() {
    for seed in 1..=150 { close_in_random_order(seed); }
}

#[test]
fn an_uninstall_without_the_checkpoint_thread_saves_every_window() {
    let mut bench = Bench::new();
    let (first, second) = (bench.open(1), bench.open(2));
    bench.app(&second).open_default_tab();
    bench.lose_checkpoint_thread();
    bench.handler.quit_for_installation();
    for window in [&first, &second] { bench.handler.destroyed(window); }
    assert_eq!(bench.saved_tabs(), [1, 2]);
}

#[test]
fn closing_without_the_config_password_leaves_the_session_alone() {
    let saved = two_windows();
    for skip in [false, true] {
        let mut bench = Bench::start(true, Some(&saved));
        let window = bench.open(1);
        if skip { bench.handler.effect(&window, Effect::CancelConfigUnlock); }
        bench.handler.checkpoint_session();
        bench.handler.event(&window, Event::SessionEnding);
        bench.handler.destroyed(&window);
        bench.finish_saves();
        assert_eq!(std::fs::read_to_string(bench.dir.join("session.json")).unwrap(), saved);
    }
}

#[test]
fn queued_effects_run_in_order_before_those_of_the_window() {
    let mut bench = Bench::new();
    let window = bench.open(1);
    bench.handler.apply(&window, true);
    window.calls.borrow_mut().clear();
    let state = bench.handler.windows.get_mut(&1).unwrap();
    state.queued.push_back((vec![Effect::SetClipboard("one".into()), Effect::Title("two".into())], None));
    state.queued.push_back((vec![Effect::SetClipboard("three".into())], None));
    state.app.run(aster_core::keymap::Action::CloseWindow);
    bench.handler.effects_ready(&window);
    assert_eq!(*window.calls.borrow(), ["copy one", "title two", "copy three", "close"]);
}

#[test]
fn a_reply_that_is_too_late_does_not_stop_the_next_one() {
    let mut bench = Bench::new();
    let window = bench.open(1);
    let pane = bench.start_shell(&window);
    let events = bench.handler.store_events.clone();
    let session = bench.handler.sessions[&(1, pane)].id();
    let stale = || AccessPrompt { session: Some((pane, crossbeam_channel::bounded(0).1)), issue: None, reply: Box::new(|_| panic!("a closed session was answered")) };
    let secret = || Ok(Some("secret".to_owned()));
    let replies = [
        StoreEvent::EnvSet(9, 0, 0, None),
        StoreEvent::EnvSet(1, pane, 99, None),
        StoreEvent::VaultAccess(1, stale()),
        StoreEvent::SerialPorts(1, pane, 99, Ok(Vec::new())),
        StoreEvent::TypeSecret { window: 9, pane, session, request: 1, enter: true, result: secret() },
        StoreEvent::TypeSecret { window: 1, pane, session, request: 99, enter: true, result: secret() },
        StoreEvent::Fill { window: 9, pane, session: Some(session), key: String::new(), request: 1, result: secret() },
        StoreEvent::Fill { window: 1, pane, session: Some(session), key: String::new(), request: 99, result: secret() },
        StoreEvent::RestartReady(99, 1, Err("late".into())),
    ];
    for reply in replies {
        bench.handler.scanning_containers = true;
        events.post(reply);
        events.post(StoreEvent::Containers(Vec::new()));
        bench.handler.drain_store();
        assert!(!bench.handler.scanning_containers);
    }
    assert!(bench.handler.vault_access.is_empty());
    bench.handler.effect(&window, Effect::Write { pane, origin: Some(pane), bytes: b"done".to_vec() });
    wait_for(|| !bench.shell.typed().is_empty());
    assert_eq!(bench.shell.typed(), "done");
}

#[test]
fn a_late_environment_reply_reaches_the_shell_in_its_new_window() {
    let mut bench = Bench::new();
    let (first, second) = (bench.open(1), bench.open(2));
    let pane = bench.start_shell(&first);
    bench.handler.windows[&1].app.terminal(pane).unwrap().lock().feed(b"\x1b]133;A\x07");
    let prepared = crate::environment_set::Prepared { command: "set".into(), reads: Vec::new() };
    bench.handler.store_events.post(StoreEvent::EnvSet(1, pane, 0, Some(prepared)));
    bench.handler.effect(&first, Effect::MovePaneWindow { pane, target: Some(2), point: None });
    bench.handler.destroyed(&first);
    bench.turn(&[&second]);
    wait_for(|| bench.shell.typed().contains("set"));
}

#[test]
fn password_prompts_are_answered_in_order_and_follow_their_pane() {
    let mut bench = Bench::new();
    let (first, second) = (bench.open(1), bench.open(2));
    let pane = bench.start_shell(&first);
    let answers = Arc::new(Mutex::new(Vec::new()));
    let (_lease, lifetime) = crossbeam_channel::bounded(0);
    let prompt = |name: &'static str, session| {
        let answers = answers.clone();
        AccessPrompt { session, issue: None, reply: Box::new(move |password| answers.lock().unwrap().push((name, password.map(|p| p.to_string())))) }
    };
    for prompt in [prompt("pane", Some((pane, lifetime.clone()))), prompt("first", None), prompt("last", None), prompt("next", Some((pane, lifetime)))] {
        bench.handler.store_events.post(StoreEvent::VaultAccess(1, prompt));
    }
    bench.handler.drain_store();
    let answer = |bench: &mut Bench, window: &Screen, password: &str| {
        use aster_core::input::{Key, Mods};
        std::thread::sleep(Duration::from_millis(550));
        bench.handler.event(window, Event::Timer);
        for ch in password.chars() { bench.handler.event(window, Event::Char(ch)); }
        bench.handler.event(window, Event::Key { key: Key::Enter, mods: Mods::NONE, pressed: true });
    };
    bench.handler.effect(&first, Effect::MovePaneWindow { pane, target: Some(2), point: None });
    for (window, password) in [(&first, "a"), (&second, "b"), (&second, "c"), (&first, "d")] { answer(&mut bench, window, password); }
    let given = std::mem::take(&mut *answers.lock().unwrap());
    let expected = [("first", "a"), ("pane", "b"), ("next", "c"), ("last", "d")];
    assert_eq!(given, expected.map(|(name, password)| (name, Some(password.to_owned()))));
    assert!(bench.handler.vault_access.is_empty());
}

#[test]
fn the_password_prompt_of_a_closed_session_gives_the_keyboard_back() {
    let mut bench = Bench::new();
    let window = bench.open(1);
    let pane = bench.start_shell(&window);
    let closed = pane + 1000;
    let (_lease, lifetime) = crossbeam_channel::bounded(0);
    let prompt = AccessPrompt { session: Some((closed, lifetime)), issue: None, reply: Box::new(|_| panic!("a closed session was answered")) };
    bench.handler.queue_access(1, prompt);
    bench.handler.event(&window, Event::Char('x'));
    bench.handler.relocate_access(1, closed, None);
    assert!(bench.handler.vault_access.is_empty());
    bench.handler.event(&window, Event::Char('y'));
    let shell = bench.shell.clone();
    wait_for(|| !shell.typed().is_empty());
    assert_eq!(shell.typed(), "y");
}

#[test]
fn settings_wait_for_the_editor_save_and_never_replace_its_text() {
    let mut bench = Bench::new();
    let window = bench.open(1);
    let text = lines(3000).to_text();
    bench.handler.effect(&window, Effect::SaveRawConfig { text: text.clone(), expected: Some(bench.file()) });
    bench.handler.effect(&window, Effect::SaveConfig(lines(4000).to_text()));
    assert_eq!(bench.handler.config, Config::default());
    bench.finish_settings_work();
    assert_eq!(bench.file(), text);
    assert_eq!(bench.handler.config.terminal.scrollback_lines, 3000);
    bench.handler.effect(&window, Effect::SaveConfig(lines(4000).to_text()));
    bench.finish_settings_work();
    assert_eq!(bench.saved_lines(), 4000);
}

#[test]
fn a_file_read_before_the_last_change_is_ignored() {
    let mut bench = Bench::new();
    let window = bench.open(1);
    let broken = || ConfigStatus::Unreadable("old".into());
    let read = StoreEvent::Config(bench.handler.writes.read_revision, None, Err(()), Err(broken()));
    bench.handler.effect(&window, Effect::SaveConfig(lines(4000).to_text()));
    bench.handler.store_events.post(read);
    bench.handler.drain_store();
    assert_ne!(bench.handler.writes.status(), broken());
    bench.finish_settings_work();
    assert_eq!(bench.handler.config.terminal.scrollback_lines, 4000);
    assert_eq!(bench.saved_lines(), 4000);
}

fn refuse_settings(bench: &mut Bench, window: &Screen) -> Instant {
    std::fs::create_dir(bench.dir.join("config.toml.lock")).unwrap();
    bench.handler.effect(window, Effect::SaveConfig(lines(3000).to_text()));
    bench.finish_settings_work();
    assert!(matches!(bench.handler.writes.status(), ConfigStatus::Unsaved(_)));
    assert_eq!(bench.handler.config.terminal.scrollback_lines, 3000);
    bench.handler.writes.retry_at().unwrap()
}

#[test]
fn a_refused_write_keeps_the_window_open_until_retry_or_discard() {
    for retry in [true, false] {
        let mut bench = Bench::new();
        let window = bench.open(1);
        refuse_settings(&mut bench, &window);
        assert!(!bench.handler.admit_restart(Restart::Settings(1)));
        bench.handler.launches.deferred.push(aster_platform::INSTALLATION_QUIT.into());
        bench.handler.quit_for_installation();
        assert_eq!(bench.handler.launches.collect(), Admission::Ready);
        bench.handler.event(&window, Event::CloseRequested);
        assert!(!window.closed() && bench.handler.windows_open());
        assert_eq!(bench.handler.config.terminal.scrollback_lines, 3000);
        std::fs::remove_dir(bench.dir.join("config.toml.lock")).unwrap();
        bench.handler.effect(&window, if retry { Effect::RetrySettings } else { Effect::DiscardSettings });
        bench.finish_settings_work();
        assert_eq!(bench.saved_lines() == 3000, retry);
        bench.close(&window);
    }
}

#[test]
fn a_refused_settings_change_is_retried_once_by_the_timer() {
    for repaired in [true, false] {
        let mut bench = Bench::new();
        let window = bench.open(1);
        let at = refuse_settings(&mut bench, &window);
        if repaired { std::fs::remove_dir(bench.dir.join("config.toml.lock")).unwrap(); }
        let revision = bench.handler.writes.revision;
        assert_eq!(bench.handler.before_wait(at - Duration::from_millis(1)).map(|next| next <= at), Some(true));
        assert_eq!(bench.handler.writes.revision, revision);
        bench.handler.before_wait(at);
        assert_eq!(bench.handler.writes.revision, revision + 1);
        bench.finish_settings_work();
        assert_eq!(bench.handler.writes.retry_at(), None);
        assert_eq!(bench.handler.writes.status() == ConfigStatus::Valid, repaired);
        assert_eq!(bench.saved_lines() == 3000, repaired);
    }
}

#[test]
fn discarding_a_refused_settings_change_reads_the_file_again() {
    let mut bench = Bench::new();
    let window = bench.open(1);
    refuse_settings(&mut bench, &window);
    bench.handler.effect(&window, Effect::DiscardSettings);
    bench.finish_settings_work();
    assert_eq!(bench.handler.config, Config::default());
    assert_eq!(bench.handler.writes.status(), ConfigStatus::Valid);
    assert_eq!(bench.handler.writes.retry_at(), None);
}

#[test]
fn a_change_refused_by_a_broken_file_is_written_over_its_repaired_text() {
    let mut bench = Bench::new();
    let window = bench.open(1);
    let broken = "terminal = [";
    std::fs::write(bench.dir.join("config.toml"), broken).unwrap();
    bench.handler.effect(&window, Effect::CheckConfigFile);
    bench.finish_settings_work();
    assert!(matches!(bench.handler.writes.status(), ConfigStatus::Unreadable(_)));
    bench.handler.effect(&window, Effect::SaveConfig(lines(3000).to_text()));
    bench.finish_settings_work();
    assert_eq!(bench.file(), broken);
    let mut repaired = Config::default();
    repaired.terminal.open_on_start = !repaired.terminal.open_on_start;
    bench.handler.effect(&window, Effect::SaveRawConfig { text: repaired.to_text(), expected: Some(broken.into()) });
    bench.finish_settings_work();
    repaired.terminal.scrollback_lines = 3000;
    assert_eq!(Config::parse(&bench.file()).unwrap(), repaired);
    assert_eq!(bench.handler.config, repaired);
    assert_eq!(bench.handler.writes.status(), ConfigStatus::Valid);
}

fn unreachable_client() -> aster_ssh::client::Request {
    aster_ssh::client::Request {
        destination: "nobody@host.invalid".into(),
        resolve: |_, _| { std::thread::sleep(Duration::from_secs(20)); Err(std::io::ErrorKind::NotFound.into()) },
        ..Default::default()
    }
}

#[test]
fn the_preview_of_a_remote_file_is_cancelled_when_its_pane_moves() {
    let mut bench = Bench::new();
    let (first, _second) = (bench.open(1), bench.open(2));
    let pane = bench.start_shell(&first);
    let (connection, client) = aster_ssh::client::start_with_reads(unreachable_client(), |error| error.into(), |_| String::new(), None);
    let _reads = client.clone();
    let (control, tickets) = crate::remote_reads::Control::new(connection.input.clone(), client);
    bench.handler.sessions.get_mut(&(1, pane)).unwrap().remote = Some(control);
    bench.handler.effect(&first, Effect::Files { pane, request: aster_core::files::FileRequest::View { remote: "/big.png".into(), preview: true, target: Some(pane) } });
    let ticket = tickets.try_recv().unwrap();
    assert!(!crate::remote_reads::cancelled(&ticket));
    bench.handler.effect(&first, Effect::MovePaneWindow { pane, target: Some(2), point: None });
    assert!(bench.handler.sessions[&(2, pane)].remote.is_some());
    assert!(crate::remote_reads::cancelled(&ticket));
}

#[test]
fn stopping_a_remote_session_closes_its_input_before_the_cleanup_runs() {
    let mut bench = Bench::new();
    let window = bench.open(1);
    let pane = bench.start_shell(&window);
    let (_connection, client) = aster_ssh::client::start_with_reads(unreachable_client(), |error| error.into(), |_| String::new(), None);
    let (input, mut received) = tokio::sync::mpsc::unbounded_channel();
    let (control, _tickets) = crate::remote_reads::Control::new(input, client);
    bench.handler.sessions.get_mut(&(1, pane)).unwrap().remote = Some(control);
    let (release, held) = crossbeam_channel::bounded::<()>(0);
    assert!(bench.handler.local_spawns.enqueue_save(move || { let _ = held.recv(); }));
    bench.handler.effect(&window, Effect::Kill { pane, host_id: None });
    assert!(matches!(received.try_recv(), Err(tokio::sync::mpsc::error::TryRecvError::Disconnected)));
    drop(release);
}
