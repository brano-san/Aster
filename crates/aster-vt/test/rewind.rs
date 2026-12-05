use super::*;

#[test]
fn snapshots_detect_grid_changes_throttle_evict_and_clear_on_screen_exit() {
    let mut t = Terminal::new(Size::new(200, 60), Options::default(), Arc::new(|_| {}));
    t.feed(b"normal\x1b[?1049h\x1b[31mfirst");
    let start = t.rewind_oldest().unwrap();
    t.feed(b" second");
    t.sample_rewind(start + INTERVAL / 2);
    assert_eq!(t.rewind.frames.len(), 1);
    t.sample_rewind(start + INTERVAL);
    let (_, copy) = t.rewind_frame(None, 0).unwrap();
    assert!(copy.screen_text().contains("first second"));
    assert_eq!(copy.term.grid()[Point::new(Line(0), Column(6))].fg, Color::Named(NamedColor::Red));
    t.feed(b"\x1b[31m");
    t.sample_rewind(start + INTERVAL * 2);
    assert_eq!(t.rewind.frames.len(), 2);
    for i in 3..70 {
        t.feed(format!("\r{i}").as_bytes());
        t.sample_rewind(start + INTERVAL * i);
    }
    assert!(t.rewind.bytes <= CAP);
    assert!((1..50).contains(&t.rewind.frames.len()));
    assert!(t.rewind_oldest().unwrap() > start);
    t.feed(b"\x1b[?1049l\x1b[?1049h");
    assert_eq!(t.rewind.frames.len(), 1);
    t.feed(b"\x1b[?1049l");
    assert!(t.rewind_frame(None, 0).is_none());
}

#[test]
fn a_small_screen_keeps_at_most_fifty_distinct_frames() {
    let mut t = Terminal::new(Size::new(8, 2), Default::default(), Arc::new(|_| {}));
    t.feed(b"\x1b[?1049h");
    let start = t.rewind_oldest().unwrap();
    for i in 1..60 {
        t.feed(format!("\r{i}").as_bytes());
        t.sample_rewind(start + INTERVAL * i);
    }
    assert_eq!(t.rewind.frames.len(), 50);
}
