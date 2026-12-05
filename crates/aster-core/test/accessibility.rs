use super::*;
use std::sync::Arc;

#[test]
fn announcements_join_completed_lines_throttle_and_discard_background_output() {
    let profile = crate::profile::Profile::new("local:a", "A", "shell", &[]);
    let mut config = crate::config::Config::default();
    config.accessibility.announce_output = true;
    let mut app = App::new(config, vec![profile.clone()], true, None, Arc::new(|| {}));
    app.open_default_tab();
    let now = app.clock();
    let old = app.focused_terminal().unwrap().clone();
    old.lock().feed("first\r\nвторая\r\n".as_bytes());
    app.update_announcer(now);
    app.update_announcer(now + std::time::Duration::from_millis(499));
    assert!(app.announcer.latest.is_none());
    app.update_announcer(now + std::time::Duration::from_millis(500));
    assert_eq!(app.announcer.latest.as_ref().unwrap().2, "first\nвторая");
    app.open_tab(profile);
    old.lock().feed(b"background\r\n");
    assert!(!old.lock().has_announcement());
    let current = app.focused_terminal().unwrap().clone();
    current.lock().feed(format!("{}\r\n", "界".repeat(550)).as_bytes());
    app.update_announcer(now + std::time::Duration::from_secs(1));
    app.update_announcer(now + std::time::Duration::from_millis(1500));
    assert_eq!(app.announcer.latest.as_ref().unwrap().2.chars().count(), 500);
}

#[test]
fn accessible_document_covers_history_and_maps_offscreen_unicode_to_cells() {
    let mut term = Terminal::new(aster_vt::Size::new(20, 3), Default::default(), Arc::new(|_| {}));
    term.feed("one\r\n界e\u{301}\r\nthree\r\nfour\r\nfive".as_bytes());
    let bounds = Rect::new(0.0, 0.0, 160.0, 48.0);
    let metrics = Metrics { w: 8.0, h: 16.0, baseline: 12.0, px: 12.0 };
    let projection = Projection::new(&term, bounds, metrics, true);
    assert_eq!(projection.text.value, "one\n界e\u{301}\nthree\nfour\nfive");
    assert_eq!(projection.positions[4..7], [Some((1, 0)), Some((1, 2)), Some((1, 2))]);
    assert_eq!(projection.first, -2);
    assert_eq!(projection.text.lines[1].bounds.h, 0.0);
    assert_eq!(projection.text.lines[2].bounds.y, 0.0);
    for _ in 0..10_010 { term.feed(b"\r\nrow"); }
    let recent = Projection::new(&term, bounds, metrics, false);
    assert!(recent.text.lines.len() <= 10_000);
    assert!(recent.positions.is_empty());
    assert!(recent.text.value.ends_with("row"));
}
