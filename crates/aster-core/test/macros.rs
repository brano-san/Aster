use super::*;
use crate::app::Effect;
use crate::config::Config;
use crate::overlay::OverlayKind;
use crate::profile::Profile;
use std::sync::Arc;

fn app(config: &str) -> App {
    let mut a = App::new(Config::parse(config).unwrap(), vec![Profile::new("local:a", "A", "a.exe", &[])], true, None, Arc::new(|| {}));
    a.set_viewport(1000, 700, 1.0);
    a.open_default_tab();
    let pane = a.focused_pane().unwrap();
    a.panes.get_mut(&pane).unwrap().pending = None;
    a.take_effects();
    a
}

#[test]
fn steps_parse_commands_and_text() {
    let steps = parse_steps(&["split-right".into(), "text:make test\r".into()]).unwrap();
    assert!(matches!(steps.as_slice(), [Step::Action(Action::SplitRight, 30_000), Step::Text(text)] if text == "make test\r"));
    assert_eq!(parse_steps(&["no-such-command".into()]).unwrap_err(), "Unknown command in macro: no-such-command");
    assert!(parse_steps(&["macro.0".into()]).unwrap_err().starts_with("Macros cannot run other macros"));
    assert_eq!(Action::from_id("macro.2"), Some(Action::RunMacro(2)));
    assert_eq!(Action::RunMacro(2).id(), "macro.2");
}

#[test]
fn a_macro_runs_its_steps_from_the_palette() {
    let mut a = app("[[macros]]\nname = \"Test here\"\nsteps = [\"text:echo one\\r\", \"split-right\"]\n");
    let before = a.tabs[a.active].root.panes().len();
    a.open_overlay(OverlayKind::Commands);
    let pick = a.overlay.as_ref().unwrap().items.iter().find(|p| p.label == "Test here").cloned().unwrap();
    assert_eq!(pick.value, "macro:0");
    a.choose(OverlayKind::Commands, pick.value);
    let effects = a.take_effects();
    assert!(effects.iter().any(|e| matches!(e, Effect::Write { bytes, .. } if bytes == b"echo one\r")));
    assert_eq!(a.tabs[a.active].root.panes().len(), before + 1);
}

#[test]
fn parameter_form_preserves_values_between_fields_and_escape_cancels() {
    let mut a = app("[[macros]]\nname='build'\nsteps=['text:{{tool:build}} {{target}}']\n");
    a.run(Action::RunMacro(0));
    assert_eq!(a.overlay.as_ref().unwrap().query, "build");
    a.focus_parameter(None, false);
    a.overlay.as_mut().unwrap().insert("test");
    a.focus_parameter(None, true);
    assert_eq!(a.overlay.as_ref().unwrap().query, "build");
    a.submit_parameters();
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Write { bytes, .. } if bytes == b"build test")));
    a.run(Action::RunMacro(0));
    a.close_overlay();
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::Write { .. })));
}

#[test]
fn macro_waits_for_new_output_across_chunks_then_for_a_new_prompt_and_confirmation() {
    let mut a = app("[[macros]]\nname='build'\nsteps=[{wait-output='ready [0-9]+'}, {wait-prompt=true}, {confirm='Continue?'}, 'text:finish']\n");
    let term = a.focused_terminal().unwrap().clone();
    term.lock().feed(b"ready 1\x1b]133;A\x07");
    a.run(Action::RunMacro(0));
    a.woken();
    assert_eq!(a.running_macro.as_ref().unwrap().label(), "Macro 1/4");
    term.lock().feed(b"\x1b[32mready \x1b[0m");
    a.woken();
    assert_eq!(a.running_macro.as_ref().unwrap().label(), "Macro 1/4");
    term.lock().feed(b"42");
    a.woken();
    assert_eq!(a.running_macro.as_ref().unwrap().label(), "Macro 2/4");
    term.lock().feed(b"\x1b]133;A\x07");
    a.woken();
    assert_eq!(a.overlay.as_ref().unwrap().placeholder(), "Continue?");
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::Write { .. })));
    a.choose(OverlayKind::MacroConfirm, "Yes".into());
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Write { bytes, .. } if bytes == b"finish")));
    assert!(a.running_macro.is_none());
}

#[test]
fn action_waiting_for_its_pane_to_regain_focus_times_out() {
    let mut a = app("[[macros]]\nname='build'\nsteps=[{wait-output='ready'}, {action='split-right',timeout-ms=10}]\n");
    a.run(Action::RunMacro(0));
    let source = a.focused_terminal().unwrap().clone();
    a.open_default_tab();
    source.lock().feed(b"ready");
    let now = a.clock();
    a.advance_macro(now);
    assert!(a.running_macro.is_some());
    a.advance_macro(now + std::time::Duration::from_millis(11));
    assert!(a.running_macro.is_none());
    assert_eq!(a.tab_toast.as_ref().unwrap().text, "Macro timed out");
}

#[test]
fn timeout_cancel_and_negative_confirmation_discard_remaining_steps() {
    let mut a = app("[[macros]]\nname='timeout'\nsteps=[{wait-output='never',timeout-ms=10},'text:unexpected']\n[[macros]]\nname='confirm'\nsteps=[{confirm='Continue?'},'text:unexpected']\n");
    a.run(Action::RunMacro(0));
    a.advance_macro(a.clock() + std::time::Duration::from_secs(1));
    assert_eq!(a.tab_toast.as_ref().unwrap().text, "Macro timed out");
    a.run(Action::RunMacro(0));
    a.on_event(crate::input::Event::Key { key: crate::input::Key::Escape, mods: crate::input::Mods::NONE, pressed: true });
    assert!(a.running_macro.is_none());
    a.run(Action::RunMacro(1));
    a.choose(OverlayKind::MacroConfirm, "No".into());
    assert!(a.running_macro.is_none());
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::Write { .. })));
}

#[test]
fn a_broken_macro_reports_the_bad_step_and_does_nothing() {
    let mut a = app("[[macros]]\nname = \"Bad\"\nsteps = [\"split-right\", \"oops\"]\n");
    let before = a.tabs[a.active].root.panes().len();
    a.run(Action::RunMacro(0));
    assert_eq!(a.tabs[a.active].root.panes().len(), before);
    assert_eq!(a.tab_toast.as_ref().unwrap().text, "Unknown command in macro: oops");
}

#[test]
fn wait_output_bounds_old_regex_context_and_finds_cross_chunk_matches() {
    let mut a = app("[[macros]]\nname='build'\nsteps=[{wait-output='(start.+end|new ready)'}]\n");
    a.run(Action::RunMacro(0));
    let term = a.focused_terminal().unwrap().clone();
    term.lock().feed(b"start");
    for _ in 0..18 { term.lock().feed(&[b'x'; 4096]); }
    term.lock().feed(b"end");
    a.woken();
    assert!(a.running_macro.is_some());
    term.lock().feed(b"new ");
    term.lock().feed(b"ready");
    a.woken();
    assert!(a.running_macro.is_none());
}

#[test]
fn moving_waiting_macro_releases_output_observer() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let mut source = app("");
    let mut dest = app("");
    let id = source.focused_pane().unwrap();
    let term = source.focused_terminal().unwrap();
    source.start_macro_steps(vec![Step::Output(WaitPattern::Validated("never".into()), 30_000)]);
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    term.lock().set_output_observer(Some(Box::new(move |_| {
        observed.fetch_add(1, Ordering::Relaxed);
        false
    })));
    assert!(!source.move_live_pane(id, &mut dest));
    assert!(source.running_macro.is_some());
    term.lock().feed(b"before");
    let before = calls.load(Ordering::Relaxed);
    assert!(before > 0);
    dest.close_pane(id);
    assert!(source.move_live_pane(id, &mut dest));
    assert!(source.running_macro.is_none());
    term.lock().feed(b"after");
    assert_eq!(calls.load(Ordering::Relaxed), before);
}

#[test]
fn macro_output_partition_invariant() {
    let bytes = format!("A{}Z", "x".repeat(5000));
    for chunk in [bytes.len(), bytes.len() - 1, 1] {
        let mut a = app("[[macros]]\nname='build'\nsteps=[{wait-output='Ax+Z'}]\n");
        a.run(Action::RunMacro(0));
        let term = a.focused_terminal().unwrap().clone();
        for part in bytes.as_bytes().chunks(chunk) { term.lock().feed(part); }
        a.woken();
        assert!(a.running_macro.is_none(), "chunk size {chunk}");
    }
}

#[test]
fn waiting_macro_bounds_compiled_pattern_storage() {
    for distinct in [false, true] {
        let mut a = app("");
        let mut steps = vec![MacroStep::Confirm { confirm: "start".into() }];
        steps.extend((0..256).map(|i| MacroStep::Output {
            pattern: if distinct { format!("item-{i}") } else { "item".into() }, timeout: None,
        }));
        let parsed = parse_steps(&steps).unwrap();
        let programs: std::collections::HashSet<_> = parsed.iter().filter_map(|s| match s {
            Step::Output(WaitPattern::Compiled(regex), _) => Some(Arc::as_ptr(regex)),
            _ => None,
        }).collect();
        assert_eq!(programs.len(), if distinct { 8 } else { 1 });
        let Step::Output(WaitPattern::Compiled(regex), _) = &parsed[1] else { panic!() };
        let weak = Arc::downgrade(regex);
        a.start_macro_steps(parsed);
        a.answer_macro(false);
        assert!(weak.upgrade().is_none());
    }
}

#[test]
fn macro_boundary_delays_next_write_until_confirmed() {
    for suffix in [b"x", b" "] {
        let mut a = app("[[macros]]\nname='build'\nsteps=[{wait-output='READY\\b'},'text:next']\n");
        a.run(Action::RunMacro(0));
        let term = a.focused_terminal().unwrap();
        term.lock().feed(b"READY");
        a.woken();
        assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::Write { .. })));
        term.lock().feed(suffix);
        a.woken();
        assert_eq!(a.take_effects().iter().any(|e| matches!(e, Effect::Write { bytes, .. } if bytes == b"next")), suffix == b" ");
    }
}

#[test]
fn palette_does_not_run_reordered_macro() {
    let mut a = app("[[macros]]\nname='build'\nsteps=['text:A']\n[[macros]]\nname='build'\nsteps=['text:B','split-right']");
    let pane = a.focused_pane().unwrap();
    a.panes.get_mut(&pane).unwrap().profile.cwd = Some("project".into());
    a.open_overlay(OverlayKind::Commands);
    a.overlay.as_mut().unwrap().set_query("build");
    let request = a.take_effects().into_iter().find_map(|e| if let Effect::ProjectCommands(id, _) = e { Some(id) } else { None }).unwrap();
    let mut config = a.config.clone();
    config.macros.reverse();
    a.set_config(config);
    a.project_commands_loaded(request, Ok(None));
    a.choose(OverlayKind::Commands, "macro:0".into());
    assert_eq!(a.panes.len(), 1);
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::Write { .. })));
    assert_eq!(a.overlay.as_ref().unwrap().query, "build");
    a.choose(OverlayKind::Commands, "macro:1".into());
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Write { bytes, .. } if bytes == b"A")));
}
