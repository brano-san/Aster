use super::*;
use aster_core::{app::App, config::Config, profile::Profile};

fn window() -> WindowState {
    let mut app = App::new(Config::default(), vec![Profile::new("local:a", "A", "a", &[])], true, None, Arc::new(|| {}));
    app.open_default_tab();
    app.open_default_tab();
    app.session_checkpoint()
}

#[test]
fn two_windows_end_session() {
    let mut writes = Vec::new();
    let mut last = None;
    for count in [2, 1] {
        let save = FinalSave::for_restart(last.as_ref(), false, true, || SessionState { windows: vec![window(); count], ..Default::default() }).unwrap();
        save.commit(|state| { writes.push(state.to_text()); Ok(()) }).unwrap();
        last = Some(save);
    }
    assert_eq!(writes.len(), 1);
    assert_eq!(SessionState::parse(&writes[0]).unwrap().windows.len(), 2);
}

#[test]
fn restart_from_tray_preserves_last_window_snapshot() {
    for success in [true, false] {
        let initial = FinalSave::new(SessionState { windows: vec![window()], ..Default::default() });
        let mut text = None;
        let result = initial.commit(|state| {
            if !success { return Err(io::Error::other("write")); }
            text = Some(state.to_text());
            Ok(())
        });
        assert_eq!(result.is_ok(), success);
        let tray = FinalSave::for_restart(Some(&initial), false, true, SessionState::default).unwrap();
        tray.commit(|state| { text = Some(state.to_text()); Ok(()) }).unwrap();
        assert_eq!(SessionState::parse(&text.unwrap()).unwrap().windows[0].tabs.len(), 2);
    }
}

#[test]
fn restart_rechecks_layout_after_save() {
    let mut revision = Revision::default();
    let layout = |name: &str, pane| {
        let mut saved = window();
        saved.tabs[0].title = Some(name.into());
        Layout(vec![(1, HashSet::from([pane]), saved)], true)
    };
    let first = revision.begin(layout("old", 1));
    assert_eq!(revision.confirm(first, || layout("new", 1)), Some(false));
    let second = revision.begin(layout("new", 1));
    assert_eq!(revision.confirm(first, || panic!()), None);
    assert_eq!(revision.confirm(second, || layout("new", 2)), Some(false));
    let third = revision.begin(layout("new", 2));
    assert_eq!(revision.confirm(third, || layout("new", 2)), Some(true));
    assert_eq!(revision.confirm(third, || panic!()), None);
    assert_eq!(revision.take_confirmed(1), HashSet::from([2]));
    let fourth = revision.begin(layout("new", 2));
    assert_eq!(revision.confirm(fourth, || { let mut changed = layout("new", 2); changed.1 = false; changed }), Some(false));
}

#[test]
fn tray_restart_after_failed_restore_keeps_both_windows() {
    for success in [true, false] {
        let initial = FinalSave::new(SessionState { windows: vec![window(), window()], ..Default::default() });
        let mut writes = Vec::new();
        let _ = initial.commit(|state| {
            if !success { return Err(io::Error::other("write")); }
            writes.push(state.windows.len());
            Ok(())
        });
        let retry = FinalSave::for_restart(Some(&initial), false, true, || SessionState { windows: vec![window()], ..Default::default() }).unwrap();
        retry.commit(|state| { writes.push(state.windows.len()); Ok(()) }).unwrap();
        assert_eq!(writes, [2]);
        assert!(FinalSave::for_restart(None, false, false, || panic!()).is_none());
        assert!(FinalSave::for_restart(None, false, true, SessionState::default).is_some());
    }
}

#[test]
fn restart_detects_closed_history_without_layout_change() {
    let mut app = App::new(Config::default(), vec![Profile::new("local:a", "A", "a", &[])], true, None, Arc::new(|| {}));
    let mut config = app.config().clone();
    config.terminal.remember_closed_tabs = true;
    app.set_config(config);
    app.open_default_tab();
    let mut revision = Revision::default();
    let key = |app: &App| Layout(vec![(1, app.restart_panes(), checkpoint(app, true))], true);
    let first = revision.begin(key(&app));
    app.open_default_tab();
    app.run(aster_core::keymap::Action::CloseTab);
    assert_eq!(revision.confirm(first, || key(&app)), Some(false));
}

#[test]
fn closing_buffers_move_into_the_final_save() {
    let name = "x".repeat(1 << 20);
    let mut app = App::new(Config::default(), vec![Profile::new("local:a", &name, "a", &[])], true, None, Arc::new(|| {}));
    app.open_default_tab();
    app.run(aster_core::keymap::Action::CloseWindow);
    let (mut copy, mut moved, mut closing) = (WindowState::default(), WindowState::default(), Closing::default());
    let (_, _, before) = crate::session_writer::allocations(|| copy = app.session_snapshot());
    let (_, _, after) = crate::session_writer::allocations(|| {
        assert!(closing.begin(&mut app));
        moved = closing.take();
    });
    eprintln!("WIRE closing before={before} after={after}");
    assert!(moved == copy && moved.tabs.len() == 1);
    assert!(before > name.len() && after < before / 10);
    assert!(app.take_closing_snapshot().is_none());
    assert!(closing.started() && !closing.begin(&mut app) && closing.take() == WindowState::default());
}

#[test]
fn a_checkpoint_keeps_closed_tabs_without_their_output() {
    use aster_core::session::NodeState;
    let mut config = Config::default();
    config.terminal.remember_closed_tabs = true;
    let mut app = App::new(config, vec![Profile::new("local:a", "A", "a", &[])], true, None, Arc::new(|| {}));
    app.open_default_tab();
    app.open_default_tab();
    app.focused_terminal().unwrap().lock().feed(b"closed output\r\n");
    app.run(aster_core::keymap::Action::CloseTab);
    let output = |state: &WindowState| {
        let NodeState::Pane(pane) = &state.closed[0].root else { panic!() };
        pane.buffer.join("\n")
    };
    assert!(output(&app.session_snapshot()).contains("closed output"));
    assert_eq!(output(&checkpoint(&app, true)), "");
}

#[test]
fn the_phase_of_a_restart_never_leaves_an_exit() {
    let states = || {
        let wait = Phase::Waiting(Restart::Settings(1), PathBuf::from("app"), Instant::now());
        [Phase::Running, Phase::Preparing, wait, Phase::Restarting, Phase::Uninstalling]
    };
    let name = |phase: &Phase| match phase {
        Phase::Running => "running",
        Phase::Preparing => "preparing",
        Phase::Waiting(..) => "waiting",
        Phase::Restarting => "restarting",
        Phase::Uninstalling => "uninstalling",
    };
    let after = |change: fn(&mut Phase)| states().map(|mut phase| {
        change(&mut phase);
        name(&phase)
    });
    assert_eq!(after(Phase::prepare), ["preparing", "preparing", "preparing", "restarting", "uninstalling"]);
    assert_eq!(after(Phase::cancel), ["running", "running", "running", "restarting", "uninstalling"]);
    assert_eq!(after(|phase| { phase.take_wait(); }), ["running", "preparing", "preparing", "restarting", "uninstalling"]);
    assert_eq!(states().map(|mut phase| phase.take_wait().is_some()), [false, false, true, false, false]);
    assert_eq!(states().map(|phase| phase.deadline().is_some()), [false, false, true, false, false]);
    assert_eq!(states().map(|phase| phase.running()), [true, false, false, false, false]);
    assert_eq!(states().map(|phase| phase.leaving()), [false, false, false, true, true]);
}
