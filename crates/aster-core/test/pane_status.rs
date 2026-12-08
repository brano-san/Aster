use super::*;
use aster_vt::{Size, Terminal};
use std::sync::Arc;

#[test]
fn quiet_question_and_long_command_prompt_mark_need_input_until_focus() {
    let mut t = Terminal::new(Size::new(80, 5), Default::default(), Arc::new(|_| {}));
    let mut state = Status::default();
    let now = Instant::now();
    t.feed(b"Continue [y/N] ");
    state.observe(now, &t, false, true);
    state.observe(now + Duration::from_secs(2), &t, false, true);
    assert!(!state.needs_input);
    state.observe(now + Duration::from_secs(3), &t, false, true);
    assert!(state.needs_input);
    state.observe(now, &t, true, false);
    assert!(!state.needs_input);
    state.long_finished();
    t.feed(b"\r\n\x1b]133;A\x07$ ");
    state.observe(now, &t, false, true);
    assert!(state.needs_input);
    assert!(!question("saved."));
}

#[test]
fn explicit_program_state_suppresses_question_and_clears_on_focus_or_exit() {
    let profile = crate::profile::Profile::new("local", "Shell", "shell", &[]);
    let mut app = App::new(Default::default(), vec![profile], true, None, Arc::new(|| {}));
    app.open_default_tab();
    let pane = app.focused_pane().unwrap();
    app.open_default_tab();
    app.on_event(crate::input::Event::Focus(true));
    let terminal = app.terminal(pane).unwrap().clone();
    terminal.lock().feed(b"Continue?\x1b]777;aster-status;working\x07");
    app.woken();
    app.update_pane_status(Instant::now() + Duration::from_secs(5));
    assert!(!app.tab_needs_input(0));
    assert_eq!(app.tab_program_state(0), Some(ProgramState::Working));
    terminal.lock().feed(b"\x1b]777;aster-status;waiting;Review\x07");
    app.woken();
    assert!(app.tab_needs_input(0));
    assert!(app.take_effects().iter().any(|e| matches!(e, Effect::Notify(n) if n.body == "Review")));
    terminal.lock().feed(b"\x1b]777;aster-status;done\x07");
    app.woken();
    assert_eq!(app.tab_program_state(0), Some(ProgramState::Done));
    assert!(!app.tab_needs_input(0));
    app.active = 0;
    app.update_pane_status(Instant::now());
    assert!(app.tab_program_state(0).is_none());
    terminal.lock().feed(b"\x1b]777;aster-status;error\x07");
    app.woken();
    assert_eq!(app.tab_program_state(0), Some(ProgramState::Error));
    app.exited(pane, Some(1));
    assert!(app.tab_program_state(0).is_none());
}

#[test]
fn active_tab_in_an_unfocused_window_does_not_need_input() {
    let mut terminal = Terminal::new(Size::new(80, 5), Default::default(), Arc::new(|_| {}));
    let now = Instant::now();
    let mut state = Status::default();
    state.long_finished();
    terminal.feed(b"\x1b]133;A\x07Password:");
    state.observe(now, &terminal, false, false);
    state.observe(now + Duration::from_secs(4), &terminal, false, false);
    assert!(!state.needs_input);
}
