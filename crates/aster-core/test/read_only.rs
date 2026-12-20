use super::*;
use crate::app::Effect;
use crate::input::{Event, Key, Mods};
use crate::keymap::Action;

fn locked() -> (App, PaneId) {
    let profile = crate::profile::Profile::new("local", "Local", "shell", &[]);
    let mut app = App::new(Default::default(), vec![profile], true, None, std::sync::Arc::new(|| {}));
    app.open_default_tab();
    let id = app.focused_pane().unwrap();
    app.panes.get_mut(&id).unwrap().pending = None;
    app.run(Action::from_id("toggle-read-only").unwrap());
    assert!(app.is_read_only(id));
    app.take_effects();
    (app, id)
}

#[test]
fn locks_block_all_text_sources_and_throttle_notices_until_unlocked() {
    let (mut app, id) = locked();
    app.on_event(Event::Char('x'));
    assert!(app.tab_toast.is_some());
    let first = app.blocked_input_at.unwrap();
    app.tab_toast = None;
    app.on_event(Event::Key { key: Key::Enter, mods: Mods::default(), pressed: true });
    app.on_event(Event::Char('\r'));
    app.paste("line\nline".into());
    app.on_event(Event::DroppedFiles(vec!["data".into()]));
    app.stream_paste_payload(id, "data".into(), false, 1, 2);
    assert!(!app.cli_writable(id) && app.cli_send_policy(id, true).is_none());
    assert!(app.tab_toast.is_none() && app.paste_confirm().is_none());
    assert!(!app.take_effects().iter().any(|e| matches!(e, Effect::Write { .. } | Effect::StreamPaste { .. } | Effect::SendFiles { .. })));
    app.blocked_input_at = Some(first - Duration::from_secs(3));
    app.on_event(Event::Char('x'));
    assert!(app.tab_toast.is_some());
    app.run(Action::ToggleReadOnly);
    app.on_event(Event::Char('x'));
    assert!(app.take_effects().iter().any(|e| matches!(e, Effect::Write { bytes, .. } if bytes == b"x")));
}

#[test]
fn broadcast_delivers_only_to_writable_panes() {
    let (mut app, locked) = locked();
    app.open_default_tab();
    let other = app.focused_pane().unwrap();
    app.panes.get_mut(&other).unwrap().pending = None;
    app.run(Action::BroadcastToAllTabs);
    app.on_event(Event::Char('x'));
    app.paste("y".into());
    let targets: Vec<_> = app.take_effects().into_iter().filter_map(|e| match e {
        Effect::Write { pane, .. } => Some(pane),
        _ => None,
    }).collect();
    assert_ne!(other, locked);
    assert_eq!(targets, [other, other]);
}

#[test]
fn redirected_input_keeps_origin_and_lock_order_across_unlock() {
    let (mut app, origin) = locked();
    app.run(Action::ToggleReadOnly);
    let destination = origin + 1;
    app.multiplexers.routes.insert(origin, (destination, 3));
    app.write(origin, b"old\r".to_vec());
    app.stream_paste_payload(origin, "paste".into(), false, 1, 0);
    app.run(Action::ToggleReadOnly);
    app.run(Action::ToggleReadOnly);
    app.write(origin, b"new".to_vec());
    let mut effects = app.take_effects().into_iter().filter(|e| matches!(e, Effect::Write { .. } | Effect::StreamPaste { .. } | Effect::DiscardPendingInput(_)));
    assert!(matches!(effects.next(), Some(Effect::Write { pane, origin: Some(id), bytes }) if pane == destination && id == origin && bytes == aster_vt::multiplexer::input(3, b"old\r")));
    assert!(matches!(effects.next(), Some(Effect::StreamPaste { pane, origin: id, .. }) if pane == destination && id == origin));
    assert!(matches!(effects.next(), Some(Effect::DiscardPendingInput(id)) if id == origin));
    assert!(matches!(effects.next(), Some(Effect::Write { pane, origin: Some(id), .. }) if pane == destination && id == origin));
    assert!(effects.next().is_none());
    app.multiplexers.routes.clear();
    app.apply_terminal_event(origin, app.panes[&origin].generation, aster_vt::VtEvent::Write(b"reply".to_vec()));
    assert!(app.take_effects().iter().any(|e| matches!(e, Effect::Write { origin: None, bytes, .. } if bytes == b"reply")));
}
