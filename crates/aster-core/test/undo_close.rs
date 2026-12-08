use super::*;
use crate::{app::Effect, config::Config, keymap::Action, profile::Profile};
use std::sync::Arc;

fn app() -> App {
    let mut config = Config::default();
    config.terminal.confirm_close = false;
    let mut app = App::new(config, vec![Profile::new("shell", "Shell", "shell", &[])], true, None, Arc::new(|| {}));
    app.open_default_tab();
    app
}

#[test]
fn undo_restores_the_original_split_process_and_output_received_while_hidden() {
    let mut app = app();
    app.run(Action::SplitRight);
    let pane = app.tabs[0].focus;
    app.set_pane_pid(pane, 42);
    app.tabs[0].root.set_ratio(&[], 0.63);
    let root = app.tabs[0].root.clone();
    let terminal = app.terminal(pane).unwrap().clone();
    app.close_user_pane(pane);
    assert!(!app.tabs[0].root.contains(pane));
    terminal.lock().feed(b"continued");
    app.run(Action::ReopenTab);
    assert_eq!(app.tabs[0].root, root);
    assert_eq!(app.tabs[0].focus, pane);
    assert!(Arc::ptr_eq(app.terminal(pane).unwrap(), &terminal));
    assert_eq!(app.panes[&pane].pid, Some(42));
    assert!(!app.take_effects().iter().any(|e| matches!(e, Effect::Kill { .. })));
}

#[test]
fn undo_creates_a_tab_when_the_original_split_has_disappeared() {
    let mut app = app();
    app.run(Action::SplitRight);
    let pane = app.tabs[0].focus;
    app.set_pane_pid(pane, 42);
    app.close_user_pane(pane);
    app.close_tab(0);
    app.run(Action::UndoClose);
    assert_eq!(app.tabs[0].root, Node::Leaf(pane));
    assert_eq!(app.tabs[0].focus, pane);
}

#[test]
fn expiry_releases_once_and_defers_last_window_close_until_the_deadline() {
    let mut app = app();
    app.config.terminal.close_window_with_last_tab = true;
    let pane = app.tabs[0].focus;
    app.set_pane_pid(pane, 42);
    app.close_user_tab(0);
    let due = app.pending_closes[0].until;
    app.expire_closed(due - Duration::from_millis(1));
    assert!(!app.take_effects().iter().any(|e| matches!(e, Effect::Close | Effect::Kill { .. })));
    app.expire_closed(due);
    app.expire_closed(due);
    let effects = app.take_effects();
    assert_eq!(effects.iter().filter(|e| matches!(e, Effect::Kill { pane: p, .. } if *p == pane)).count(), 1);
    assert_eq!(effects.iter().filter(|e| matches!(e, Effect::Close)).count(), 1);
    assert!(!app.panes.contains_key(&pane));
    assert_eq!(app.closed_tabs.len(), 1);
}

#[test]
fn quitting_releases_hidden_sessions_and_zero_timeout_closes_immediately() {
    for seconds in [0, 10] {
        let mut app = app();
        app.config.terminal.undo_close_seconds = seconds;
        let pane = app.tabs[0].focus;
        app.set_pane_pid(pane, 42);
        app.close_user_tab(0);
        assert_eq!(app.pending_closes.len(), usize::from(seconds > 0));
        app.close_all();
        assert_eq!(app.take_effects().iter().filter(|e| matches!(e, Effect::Kill { pane: p, .. } if *p == pane)).count(), 1);
        assert!(!app.undo_close());
    }
}
