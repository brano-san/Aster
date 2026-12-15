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
    let projection = Projection::new(&term, bounds, metrics, 4..7, None);
    assert_eq!(projection.text.value, "one\n界e\u{301}\nthree\nfour\nfive");
    assert_eq!(projection.positions, [(1, 0), (1, 2)]);
    for index in 5..7 {
        assert_eq!(Projection::new(&term, bounds, metrics, index..index + 1, None).positions, [(1, 2)]);
    }
    assert_eq!(projection.first, -2);
    assert_eq!(projection.text.lines[1].bounds.h, 0.0);
    assert_eq!(projection.text.lines[2].bounds.y, 0.0);
    for _ in 0..10_010 { term.feed(b"\r\nrow"); }
    let recent = Projection::new(&term, bounds, metrics, 0..0, None);
    assert!(recent.text.lines.len() <= 10_000);
    assert!(recent.positions.is_empty());
    assert!(recent.text.value.ends_with("row"));
}

#[test]
fn projected_document_reuses_unchanged_text_and_throttles_only_output() {
    let source = Arc::new(aster_vt::FairMutex::new(Terminal::new(aster_vt::Size::new(12, 3), Default::default(), Arc::new(|_| {}))));
    let now = std::time::Instant::now();
    let mut cache = DocumentCache::default();
    let bounds = Rect::new(0.0, 0.0, 120.0, 48.0);
    let metrics = Metrics { w: 10.0, h: 16.0, px: 12.0, baseline: 12.0 };
    let original = cache.document(&source, bounds, metrics, now);
    source.lock().feed(b"new");
    assert!(Arc::ptr_eq(&original.0, &cache.document(&source, bounds, metrics, now).0));
    let due = cache.due.unwrap();
    let updated = cache.document(&source, bounds, metrics, due);
    assert!(updated.value.starts_with("new"));
    assert!(Arc::ptr_eq(&updated.0, &cache.document(&source, bounds, metrics, due).0));
    source.lock().resize(aster_vt::Size::new(10, 4));
    assert!(!Arc::ptr_eq(&updated.0, &cache.document(&source, bounds, metrics, due).0));
}


#[test]
fn one_announcement_is_delivered_once_across_focus_changes() {
    let mut last = None;
    let mut tree = Tree { focus: Some(5), announcement: Some((4, 5, "ready".into())), ..Default::default() };
    assert_eq!(tree.fresh_announcement(&mut last), Some((5, "ready")));
    tree.focus = None;
    assert_eq!(tree.fresh_announcement(&mut last), None);
    tree.focus = Some(5);
    assert_eq!(tree.fresh_announcement(&mut last), None);
    tree.announcement = Some((5, 5, "again".into()));
    assert_eq!(tree.fresh_announcement(&mut last), Some((5, "again")));
}

#[test]
fn scrolling_reuses_only_unchanged_unselected_history_and_keeps_offsets_visible() {
    let source = Arc::new(aster_vt::FairMutex::new(Terminal::new(aster_vt::Size::new(12, 4), Default::default(), Arc::new(|_| {}))));
    let mut cache = DocumentCache::default();
    let bounds = Rect::new(0.0, 0.0, 120.0, 64.0);
    let metrics = Metrics { w: 10.0, h: 16.0, px: 12.0, baseline: 12.0 };
    source.lock().feed("界e\u{301} 123456789\r\n\r\n".repeat(4000).as_bytes());
    let mut now = std::time::Instant::now();
    for step in [0, 1, 1, 3000, 9000, -1, -5000, -9000, 2, 1] {
        if step == 2 { source.lock().feed(b"updated"); }
        source.lock().scroll(aster_vt::Scroll::Delta(step));
        now += std::time::Duration::from_secs(1);
        let document = cache.document(&source, bounds, metrics, now);
        let exact = Projection::new(&source.lock(), bounds, metrics, 0..0, None);
        assert_eq!(*document, exact.text);
        assert!(document.lines.iter().filter(|line| line.bounds.h == 0.0).all(|line| line.offsets.capacity() == 0));
    }
    source.lock().feed(b"\x1b[?1049hnew");
    let new = cache.document(&source, bounds, metrics, now + std::time::Duration::from_secs(1));
    assert!(!new.value.contains('界'));
}
