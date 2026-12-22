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
    assert!(!app.tab_frame(0).needs_input);
    assert_eq!(app.tab_frame(0).state, Some(ProgramState::Working));
    terminal.lock().feed(b"\x1b]777;aster-status;waiting;Review\x07");
    app.woken();
    assert!(app.tab_frame(0).needs_input);
    assert!(app.take_effects().iter().any(|e| matches!(e, Effect::Notify(n) if n.body == "Review")));
    terminal.lock().feed(b"\x1b]777;aster-status;done\x07");
    app.woken();
    assert_eq!(app.tab_frame(0).state, Some(ProgramState::Done));
    assert!(!app.tab_frame(0).needs_input);
    app.active = 0;
    app.update_pane_status(Instant::now());
    assert!(app.tab_frame(0).state.is_none());
    terminal.lock().feed(b"\x1b]777;aster-status;error\x07");
    app.woken();
    assert_eq!(app.tab_frame(0).state, Some(ProgramState::Error));
    app.exited(pane, Some(1));
    assert!(app.tab_frame(0).state.is_none());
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

#[test]
fn unchanged_non_prompt_is_cached_but_input_and_new_output_are_observed() {
    let mut a = App::new(Default::default(), vec![crate::profile::Profile::new("local:a", "Shell", "shell", &[])], true, None, Arc::new(|| {}));
    a.open_default_tab();
    let id = a.focused_pane().unwrap();
    a.panes.get_mut(&id).unwrap().pending = None;
    let term = a.focused_terminal().unwrap();
    term.lock().feed(b"ordinary");
    a.woken();
    assert!(a.panes[&id].status.non_prompt.is_some());
    a.woken();
    assert_eq!(a.panes[&id].status.prompt_reads, 1);
    a.note_input(id, b"a");
    a.woken();
    assert_eq!(a.panes[&id].status.prompt_reads, 2);
    term.lock().feed(b"\r\x1b[2KPassword: ");
    a.woken();
    assert!(a.password_prompt(id).is_some());
    assert!(a.panes[&id].status.non_prompt.is_none());
    a.config.terminal.sudo_passwords = false;
    a.woken();
    assert!(a.password_prompt(id).is_none());
    a.config.terminal.sudo_passwords = true;
    a.woken();
    assert!(a.password_prompt(id).is_some());
}

#[test]
fn tabs_opened_at_different_times_share_one_program_probe() {
    let mut a = crate::support::with_tabs(crate::profile::Profile::new("local", "Shell", "shell", &[]), 16);
    a.focused = true;
    let start = a.clock();
    for i in 0..16u32 {
        let pane = a.panes.get_mut(&a.tabs[i as usize].focus).unwrap();
        pane.pid = Some(i + 1);
        pane.status.next_probe = Some(start + Duration::from_millis(u64::from(i) * 130));
    }
    let mut last = vec![start; 16];
    let mut batches = Vec::new();
    for step in 0..1200u64 {
        let now = start + Duration::from_millis(step * 10);
        a.poll_foreground_programs(now);
        let asked: Vec<_> = a.take_effects().into_iter().filter_map(|e| match e {
            Effect::ForegroundChild { request, pid } => Some((request, pid)),
            _ => None,
        }).collect();
        if asked.is_empty() { continue; }
        for &(_, pid) in &asked {
            let last = &mut last[pid as usize - 1];
            assert!(now - *last <= super::PROBE_PERIOD);
            *last = now;
        }
        batches.push((now - start, asked.len()));
        a.foreground_children_ready(asked.into_iter().map(|(request, pid)| (request, pid, None)));
    }
    let settled: Vec<_> = batches.iter().filter(|(at, _)| *at >= Duration::from_secs(4)).collect();
    assert!(settled.iter().all(|(_, panes)| *panes == 16), "{batches:?}");
    assert_eq!(settled.len(), 4, "{batches:?}");
}
