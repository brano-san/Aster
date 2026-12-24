use super::*;

impl Terminal {
    fn feed_at_tick(&mut self, bytes: &[u8]) {
        let now = self.rewind.checked.map_or_else(Instant::now,|(time,_)| time);
        self.feed_timed(bytes,false,|| now);
    }
}

#[test]
fn a_rewound_frame_keeps_its_text_when_resized() {
    let mut t = Terminal::new(Size::new(20, 4), Options::default(), Arc::new(|_| {}));
    t.feed_at_tick(b"\x1b[?1049hhello");
    let (_, mut frame) = t.rewind_frame(None, 0).unwrap();
    assert_eq!(frame.screen_text(), "hello");
    frame.resize(Size::new(24, 5));
    assert_eq!(frame.screen_text(), "hello");
}

#[test]
fn snapshots_detect_grid_changes_throttle_evict_and_clear_on_screen_exit() {
    let mut t = Terminal::new(Size::new(200, 60), Options::default(), Arc::new(|_| {}));
    t.feed_at_tick(b"normal\x1b[?1049h\x1b[31mfirst");
    let start = t.rewind_oldest().unwrap();
    t.feed_at_tick(b" second");
    t.sample_rewind(start + INTERVAL / 2);
    assert_eq!(t.rewind.frames.len(), 1);
    t.sample_rewind(start + INTERVAL);
    let (_, copy) = t.rewind_frame(None, 0).unwrap();
    assert!(copy.screen_text().contains("first second"));
    assert_eq!(copy.term.grid()[Point::new(Line(0), Column(6))].fg, Color::Named(NamedColor::Red));
    t.feed_at_tick(b"\x1b[31m");
    t.sample_rewind(start + INTERVAL * 2);
    assert_eq!(t.rewind.frames.len(), 2);
    for i in 3..70 {
        t.feed_at_tick(format!("\r{i}").as_bytes());
        t.sample_rewind(start + INTERVAL * i);
    }
    assert!(t.rewind.bytes <= CAP);
    assert!((1..50).contains(&t.rewind.frames.len()));
    assert!(t.rewind_oldest().unwrap() > start);
    t.feed_at_tick(b"\x1b[?1049l\x1b[?1049h");
    assert_eq!(t.rewind.frames.len(), 1);
    t.feed_at_tick(b"\x1b[?1049l");
    assert!(t.rewind_frame(None, 0).is_none());
}

#[test]
fn a_small_screen_keeps_at_most_fifty_distinct_frames() {
    let mut t = Terminal::new(Size::new(8, 2), Default::default(), Arc::new(|_| {}));
    t.feed_at_tick(b"\x1b[?1049h");
    let start = t.rewind_oldest().unwrap();
    for i in 1..60 {
        t.feed_at_tick(format!("\r{i}").as_bytes());
        t.sample_rewind(start + INTERVAL * i);
    }
    assert_eq!(t.rewind.frames.len(), 50);
}

#[test]
fn cursor_only_frames_share_pixels_and_preserve_distinct_cursor_positions() {
    let mut t = Terminal::new(Size::new(160,50), Options::default(), Arc::new(|_| {}));
    t.feed_at_tick("\x1b[?1049he\u{301}".as_bytes());
    let start = t.rewind_oldest().unwrap();
    let first = t.rewind.bytes;
    for col in 3..=51 {
        t.feed_at_tick(format!("\x1b[{col}G").as_bytes());
        t.sample_rewind(start + INTERVAL * (col-2));
    }
    assert_eq!(t.rewind.frames.len(),50);
    assert_eq!(t.rewind.bytes, first + 49 * size_of::<(Instant, Image)>());
    assert!(t.rewind.bytes < first * 2);
    assert_eq!(t.rewind_frame(None,-1).unwrap().1.cursor().col,49);
    t.feed_at_tick(b"Z");
    t.sample_rewind(start + INTERVAL * 50);
    assert_eq!(t.rewind.frames.len(),50);
    assert!(t.rewind_frame(None,0).unwrap().1.screen_text().contains('Z'));
    assert!(!t.rewind_frame(None,-1).unwrap().1.screen_text().contains('Z'));
    assert!(t.rewind.bytes > first * 2);
}

#[test]
fn palette_combining_private_and_resize_preserve_rewind_isolation() {
    let mut t = Terminal::new(Size::new(8,3), Default::default(), Arc::new(|_| {}));
    t.feed_at_tick("\x1b[?1049he\u{301}".as_bytes());
    let start = t.rewind_oldest().unwrap();
    t.feed_at_tick(b"\x1b]4;1;#123456\x07");
    t.sample_rewind(start + INTERVAL);
    assert_eq!(t.rewind.frames.len(),2);
    assert!(Arc::ptr_eq(&t.rewind.frames[0].1.grid,&t.rewind.frames[1].1.grid));
    assert_ne!(t.rewind.frames[0].1.colors,t.rewind.frames[1].1.colors);
    t.feed_at_tick("\re\u{300}".as_bytes());
    t.sample_rewind(start + INTERVAL * 2);
    assert_eq!(t.rewind.frames.len(),3);
    assert!(!Arc::ptr_eq(&t.rewind.frames[1].1.grid,&t.rewind.frames[2].1.grid));
    t.feed_at_tick(b"\x1b[2G");
    t.term.grid_mut()[Point::new(Line(0),Column(0))].flags.insert(crate::protected_output::PRIVATE);
    t.sample_rewind(start + INTERVAL * 3);
    assert_eq!(t.rewind.frames.len(),3);
    t.term.grid_mut()[Point::new(Line(0),Column(0))].flags.remove(crate::protected_output::PRIVATE);
    t.resize(Size::new(10,4));
    t.feed_at_tick(b"z");
    t.sample_rewind(start + INTERVAL * 4);
    assert_eq!(t.rewind.frames.back().unwrap().1.size,Size::new(10,4));
}

#[test]
fn rewind_uses_the_same_clock_before_and_after_the_interval_boundary() {
    let mut t = Terminal::new(Size::new(8,3),Default::default(),Arc::new(|_| {}));
    let start = Instant::now();
    t.feed_timed(b"\x1b[?1049ha",false,|| start);
    t.feed_timed(b"b",false,|| start+Duration::from_millis(249));
    assert_eq!(t.rewind.frames.len(),1);
    t.sample_rewind(start+Duration::from_millis(250));
    assert_eq!(t.rewind.frames.len(),2);
    t.feed_timed(b"c",false,|| start+Duration::from_millis(500));
    assert_eq!(t.rewind.frames.len(),3);
    assert_eq!(t.rewind_frame(None,0).unwrap().1.screen_text().trim(),"abc");
}

#[test]
fn inactive_rules_skip_screen_text_and_private_cells_stay_blocked() {
    let mut t = Terminal::new(Size::new(16,3),Default::default(),Arc::new(|_| {}));
    t.feed(b"\x1b[?1049h");
    t.protect_input(b"private-input");
    let now = Instant::now();
    let filter = t.protected_output.as_ref().unwrap();
    assert!(filter.blocks_snapshot(now,|| "a private-input".into()));
    assert!(!filter.blocks_snapshot(now+Duration::from_secs(61),|| panic!()));
    t.feed(b"private-input");
    assert!(Image::capture(&t).is_none());
}

#[test]
fn compact_combining_indices_round_trip_multiple_marks() {
    let mut t = Terminal::new(Size::new(160,50),Default::default(),Arc::new(|_| {}));
    t.feed("e\u{301}\u{300}".repeat(8000).as_bytes());
    let image = Image::capture(&t).unwrap();
    assert_eq!(std::mem::size_of_val(&*image.grid.combining),128000);
    assert!(image.grid.matches(&image.terminal()));
}
