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

#[test]
fn restart_detaches_only_surviving_persistent_panes() {
    let mut app = app();
    app.config.terminal.persistent_sessions = true;
    let visible = app.tabs[0].focus;
    app.set_pane_pid(visible, 41);
    app.set_pane_host_id(visible, Some(11));
    app.run(Action::SplitRight);
    let hidden = app.tabs[0].focus;
    app.set_pane_pid(hidden, 42);
    app.set_pane_host_id(hidden, Some(12));
    app.close_user_pane(hidden);
    let keep = app.restart_panes();
    assert!(keep.contains(&visible));
    assert!(!keep.contains(&hidden));
    assert!(app.undo_close());
    assert!(app.restart_panes().contains(&hidden));
    app.close_user_tab(0);
    assert!(app.restart_panes().is_empty());
}

#[test]
fn undo_toast_disappears_after_two_seconds_but_the_live_session_can_still_be_restored() {
    let mut a = app();
    let pane = a.tabs[0].focus;
    a.set_pane_pid(pane, 42);
    a.close_user_tab(0);
    let until = a.pending_closes[0].until;
    let hide = until - Duration::from_secs(8);
    assert!(a.undo_toast_rect(hide - Duration::from_millis(1)).is_some());
    a.mark_drawn(hide);
    a.on_timer();
    assert!(a.needs_redraw());
    assert!(a.undo_toast_rect(hide).is_none());
    assert_eq!(a.pending_closes[0].until, until);
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::Kill { .. })));
    a.run(Action::UndoClose);
    assert_eq!(a.focused_pane(), Some(pane));
    assert_eq!(a.panes[&pane].pid, Some(42));
}

#[test]
fn toast_cannot_outlive_a_short_undo_timeout() {
    let mut a = app();
    a.config.terminal.undo_close_seconds = 1;
    a.set_pane_pid(a.tabs[0].focus, 42);
    a.close_user_tab(0);
    let due = a.pending_closes[0].until;
    assert!(a.undo_toast_rect(due - Duration::from_millis(1)).is_some());
    assert!(a.undo_toast_rect(due).is_none());
}

#[test]
fn undo_button_at_the_top_activates_only_on_release_inside() {
    use crate::input::{Event, MouseButton};
    let mut a = app();
    a.set_viewport(900, 600, 1.0);
    a.open_default_tab();
    a.chrome = a.tab_chrome();
    a.set_pane_pid(a.focused_pane().unwrap(), 42);
    a.close_user_tab(1);
    let (frame, button) = a.undo_toast_rect(a.clock()).unwrap();
    assert!(frame.y <= a.chrome.content.y + 13.0);
    assert!((frame.x + frame.w * 0.5 - 450.0).abs() <= 1.0);
    let (x, y) = (button.x + 5.0, button.y + 5.0);
    assert!(!a.undo_hit(frame.x + 1.0, y));
    let down = Event::MouseDown { x, y, button: MouseButton::Left, clicks: 1 };
    a.on_event(down.clone());
    assert!(a.undo_pressed && a.tabs.len() == 1);
    a.on_event(Event::MouseUp { x: 1.0, y, button: MouseButton::Left });
    assert!(!a.undo_pressed && a.tabs.len() == 1);
    a.on_event(down);
    let hide = a.pending_closes[0].toast_until.unwrap();
    a.mark_drawn(hide);
    a.on_timer();
    assert!(a.undo_hit(x, y), "a click in progress can finish after the toast deadline");
    a.on_event(Event::MouseUp { x, y, button: MouseButton::Left });
    assert_eq!(a.tabs.len(), 2);
}

#[test]
fn an_expiring_tab_does_not_change_the_selected_closed_tab() {
    let mut a = app();
    a.open_default_tab();
    a.tabs[a.active].title = Some("old".into());
    a.close_tab(a.active);
    a.open_default_tab();
    a.tabs[a.active].title = Some("other".into());
    a.set_pane_pid(a.focused_pane().unwrap(), 9);
    a.close_user_tab(a.active);
    let until = a.pending_closes[0].until;
    a.open_overlay(crate::overlay::OverlayKind::Tabs);
    a.overlay.as_mut().unwrap().set_query("old");
    a.expire_closed(until);
    let value = a.overlay.as_ref().unwrap().selected_value().unwrap();
    assert!(a.choose_tab_pick(&value));
    assert_eq!(a.tabs[a.active].title.as_deref(), Some("old"));
}
