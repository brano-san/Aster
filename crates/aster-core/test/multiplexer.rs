use super::*;
use crate::{config::Config, profile::Profile};
use std::sync::Arc;

fn entered() -> (App, PaneId, u64) {
    let mut app = App::new(Config::default(), vec![Profile::new("local:test", "Test", "shell", &[])], true, None, Arc::new(|| {}));
    app.open_default_tab();
    let source = app.focused_pane().unwrap();
    app.mux_event(source, Event::Enter);
    let token = app.multiplexers.groups[&source].token;
    (app, source, token)
}

#[test]
fn window_listing_accepts_the_32nd_window_and_rejects_the_33rd() {
    let (mut app, source, token) = entered();
    for id in 1..=32 { app.mux_event(source, Event::Listed(token, id, Layout::Pane(id), id.to_string())); }
    assert_eq!(app.multiplexers.groups[&source].found.len(), 32);
    assert!(!app.multiplexers.groups[&source].truncated);
    app.mux_event(source, Event::Listed(token, 33, Layout::Pane(33), "33".into()));
    assert_eq!(app.multiplexers.groups[&source].found.len(), 32);
    assert!(app.multiplexers.groups[&source].truncated);
    app.mux_event(source, Event::ListEnd(Some(token), true));
    let windows = &app.multiplexers.groups[&source].windows;
    assert!(windows.contains_key(&32));
    assert!(!windows.contains_key(&33));
}

#[test]
fn immediate_reattach_requires_a_successful_listing_in_the_previous_session() {
    for success in [false, true] {
        let (mut app, source, token) = entered();
        app.mux_event(source, Event::Listed(token, 1, Layout::Pane(1), "one".into()));
        app.mux_event(source, Event::ListEnd(Some(token), success));
        app.mux_event(source, Event::Exit);
        app.take_effects();
        app.mux_event(source, Event::Enter);
        assert_eq!(app.take_effects().iter().any(|e| matches!(e, Effect::Write {bytes,..} if bytes.starts_with(b"list-windows"))), success);
    }
}
