use super::*;
use crate::motion::HOVER_FADE;

#[test]
fn hover_hands_over_independently_on_each_surface() {
    let mut hover = HoverState::default();
    let now = Instant::now();
    let ink = Color::rgba(0x10203080);

    for glow in [&mut hover.menu, &mut hover.overlay, &mut hover.settings, &mut hover.profiles, &mut hover.files] {
        assert!(glow.aim(Some(1), true, now));
    }
    assert!(hover.tabs.aim(Some(TabHover::Tab(1)), true, now));
    assert!(hover.window.aim(Some(HitArea::Minimize), true, now));

    let handover = now + HOVER_FADE;
    let middle = handover + HOVER_FADE / 2;
    assert!(hover.tabs.aim(Some(TabHover::Plus), true, handover));
    assert!(hover.window.aim(Some(HitArea::Close), true, handover));
    assert_eq!(fill(&hover.tabs, TabHover::Tab(1), middle, ink), Some(ink.alpha(16)));
    assert_eq!(fill(&hover.tabs, TabHover::Plus, middle, ink), Some(ink.alpha(112)));
    assert_eq!(fill(&hover.window, HitArea::Minimize, middle, ink), Some(ink.alpha(16)));
    assert_eq!(fill(&hover.window, HitArea::Close, middle, ink), Some(ink.alpha(112)));

    for glow in [&mut hover.menu, &mut hover.overlay, &mut hover.settings, &mut hover.profiles, &mut hover.files] {
        assert_eq!(fill(glow, 1, handover, ink), Some(ink));
        assert!(glow.aim(Some(2), true, handover));
        assert_eq!(fill(glow, 1, middle, ink), Some(ink.alpha(16)));
        assert_eq!(fill(glow, 2, middle, ink), Some(ink.alpha(112)));
        assert!(!glow.aim(Some(2), true, handover + HOVER_FADE));
    }
}

#[test]
fn hover_commits_the_target_without_motion_when_disabled() {
    let mut glow = HoverState::default().files;
    let now = Instant::now();
    let ink = Color::rgba(0x10203080);
    assert!(glow.aim(Some(1), true, now));
    assert!(!glow.aim(Some(2), false, now + HOVER_FADE / 2));
    assert_eq!(fill(&glow, 1, now, ink), None);
    assert_eq!(fill(&glow, 2, now, ink), Some(ink));
}

#[test]
fn link_cache_follows_terminal_changes() {
    let terminal: Shared = Arc::new(FairMutex::new(Terminal::new(Size::new(40, 3), Default::default(), Arc::new(|_| {}))));
    terminal.lock().feed(b"see https://a.example/x now");
    let mut cache = LinkCache::default();
    let first = cache.link(1, &terminal, false, 0, 6).expect("a link under the pointer");
    assert_eq!(first.target, "https://a.example/x");
    assert_eq!(first.segments, vec![(0, 4, 23)]);
    assert_eq!(cache.link(1, &terminal, false, 0, 1), None);
    assert_eq!(cache.link(1, &terminal, false, 0, 6), Some(first.clone()));
    assert_eq!(cache.link(2, &terminal, false, 0, 6).map(|l| l.pane), Some(2));
    terminal.lock().feed(b"\r\x1b[2Kopen https://b.example/y");
    assert_eq!(cache.link(1, &terminal, false, 0, 6).map(|l| l.target), Some("https://b.example/y".to_owned()));
    terminal.lock().feed(b"\r\x1b[2Kmain.rs:12 done");
    assert_eq!(cache.link(1, &terminal, false, 0, 2), None);
    assert_eq!(cache.link(1, &terminal, true, 0, 2).map(|l| l.target), Some("main.rs:12".to_owned()));
    terminal.lock().feed(b"\x1b[?1000h");
    assert_eq!(cache.link(1, &terminal, true, 0, 2), None);
    let other: Shared = Arc::new(FairMutex::new(Terminal::new(Size::new(40, 3), Default::default(), Arc::new(|_| {}))));
    other.lock().feed(b"https://c.example/z");
    assert_eq!(cache.link(1, &other, false, 0, 3).map(|l| l.target), Some("https://c.example/z".to_owned()));
}

#[test]
fn explicit_link_wins_over_detected_url_and_groups_separate_rows() {
    let terminal: Shared = Arc::new(FairMutex::new(Terminal::new(Size::new(40, 4), Default::default(), Arc::new(|_| {}))));
    terminal.lock().feed(b"\x1b]8;id=first;https://target.test\x07https://label.test\x1b]8;;\x07\r\n.\x1b]8;id=first;https://target.test\x07two\x1b]8;;\x07.\r\n\x1b]8;id=other;https://target.test\x07third");
    let mut cache = LinkCache::default();
    let link = cache.link(1, &terminal, false, 0, 5).unwrap();
    assert_eq!(link.target, "https://target.test");
    assert_eq!(link.segments, [(0, 0, 18), (1, 1, 4)]);
    assert_eq!(cache.link(1, &terminal, false, 1, 3), Some(link));
    assert!(cache.link(1, &terminal, false, 1, 4).is_none());
}

#[test]
fn hover_captures_only_the_current_chain_and_prefers_explicit_links() {
    let source = Arc::new(FairMutex::new(Terminal::new(Size::new(200, 60), Default::default(), Arc::new(|_| {}))));
    source.lock().feed(b"\x1b[60H\x1b]8;;https://target.test\x07label\x1b]8;;\x07 https://other.test");
    let mut cache = LinkCache::default();
    assert!(cache.link(1, &source, true, 59, 2).unwrap().explicit);
    assert!(cache.line.text.is_empty());
    assert_eq!(cache.link(1, &source, true, 59, 10).unwrap().target, "https://other.test");
    assert_eq!(cache.line.text.len(), 200);
    source.lock().resize(Size::new(12, 4));
    source.lock().feed(b"\x1b[H\x1b[2Jhttps://a.example/x");
    assert_eq!(cache.link(1, &source, false, 1, 0).unwrap().target, "https://a.example/x");
    assert!(cache.link(1, &source, false, 4, 0).is_none());
}
