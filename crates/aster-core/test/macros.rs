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
    assert_eq!(steps, [Step::Action(Action::SplitRight), Step::Text("make test\r".into())]);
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
fn a_broken_macro_reports_the_bad_step_and_does_nothing() {
    let mut a = app("[[macros]]\nname = \"Bad\"\nsteps = [\"split-right\", \"oops\"]\n");
    let before = a.tabs[a.active].root.panes().len();
    a.run(Action::RunMacro(0));
    assert_eq!(a.tabs[a.active].root.panes().len(), before);
    assert_eq!(a.tab_toast.as_ref().unwrap().text, "Unknown command in macro: oops");
}
