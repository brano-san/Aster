use super::*;
use std::sync::Arc;

#[test]
fn terminal_decorations_share_ruler_geometry_and_respect_disabled_settings() {
    let mut t = Terminal::new(aster_vt::Size::new(30, 8), Default::default(), Arc::new(|_| {}));
    t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07cmd\r\n\x1b]133;C\x07output\r\n\x1b]133;D;1\x07");
    let pane = Rect::new(0.0, 0.0, 300.0, 100.0);
    let cfg = config::Terminal::default();
    let d = Decorations::new(&mut t, &cfg, pane, pane, 10.0, 1.0, &mut TextCache::default());
    assert_eq!(d.strips, [(Rect::new(0.0, 0.0, 3.0, 20.0), status_color(Some(1)))]);
    assert_ne!(status_color(Some(0)), status_color(Some(1)));
    assert_ne!(status_color(None), status_color(Some(0)));
    let (track, index, total) = d.ticks.unwrap();
    let mut projection = crate::search::Projection::default();
    let ticks = projection.update(track, &index, None, total);
    assert_eq!(ticks.len(), 1);
    assert_eq!(ticks[0].rect.y, 18.0);
    assert!(d.header.is_none() && d.chip.is_none());
    let cfg = config::Terminal { command_status_strip: false, sticky_command: false, new_output_chip: false, ..cfg };
    let d = Decorations::new(&mut t, &cfg, pane, pane, 10.0, 1.0, &mut TextCache::default());
    assert!(d.ticks.is_none() && d.strips.is_empty() && d.header.is_none() && d.chip.is_none());
}

#[test]
fn pane_text_cache_reuses_labels_and_updates_changed_keys() {
    let mut cache = TextCache::default();
    let mut command = StickyCommand { id: 1, command: "one\ntwo", prompt_offset: 5, duration_ms: 1001, running: true };
    cache.header(&command, None);
    assert_eq!(cache.title, "one two");
    let title = cache.title.as_ptr();
    let detail = cache.detail.as_ptr();
    command.duration_ms = 1020;
    cache.header(&command, None);
    assert_eq!(cache.title.as_ptr(), title);
    assert_eq!(cache.detail.as_ptr(), detail);
    command.id = 2;
    command.command = "other";
    command.running = false;
    cache.header(&command, Some(2));
    assert_eq!(cache.title, "other");
    assert!(cache.detail.contains("2"));
    let first = cache.tooltip("/tmp/a", None).as_ptr();
    assert_eq!(cache.tooltip("/tmp/a", None).as_ptr(), first);
    assert_eq!(cache.tooltip("/tmp/b", None), "/tmp/b");
    let mask = crate::secret_mask::Patterns::compile(&[]).0;
    assert_eq!(cache.tooltip("https://example.test/?sig=sample", Some(&mask)), "https://example.test/?sig=[redacted]");
}
