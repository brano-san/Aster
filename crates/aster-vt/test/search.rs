use super::*;

#[test]
fn dense_search_visits_only_matches_in_the_viewport() {
    let mut search = Search::new(compile("row", SearchOptions::default()).unwrap());
    for row in -100_000..0 { search.history.push(Span { start: (row,0), end: (row,2) },80); }
    search.current = search.groups()[0].get(50_000);
    VISITS.with(|n| n.set(0));
    let visible = search.visible(50_015, 32, 80);
    assert_eq!(visible.len(), 32);
    assert!(visible[15].current);
    assert_eq!(search.status().current, Some(50_001));
    assert!(VISITS.with(|n| n.get()) <= 80);
}

#[test]
fn refresh_includes_entire_wrapped_history_prefix() {
    let mut t = crate::Terminal::new(crate::Size::new(4,2), Default::default(), std::sync::Arc::new(|_| {}));
    t.feed(b"abcdefghijklmnop");
    t.set_search("abcdefghijkl", Default::default()).unwrap();
    assert_eq!(t.search_status().unwrap().count, 1);
    t.feed(b"q");
    assert_eq!(t.search_status().unwrap().count, 1);
}

#[test]
fn overview_limit_counts_distinct_rows() {
    let mut search = Search::new(compile("a", Default::default()).unwrap());
    for line in 0..120 {
        for col in 0..100 { search.screen.push(Span { start: (line,col), end: (line,col) }); }
    }
    assert_eq!(search.collect_rows(0,120).len(), 120);
}

#[test]
fn streaming_history_keeps_surviving_spans_and_reuses_the_screen() {
    let mut t = crate::Terminal::new(crate::Size::new(8,3), crate::Options { scrollback: 100, ..Default::default() }, std::sync::Arc::new(|_| {}));
    t.feed(&b"a a\r\n".repeat(103));
    t.set_search("a", Default::default()).unwrap();
    assert_eq!(t.search_status().unwrap().count, 204);
    assert!(t.search_jump_to_row(50));
    t.scroll(crate::Scroll::Bottom);
    let search = t.search.as_ref().unwrap();
    let survivor = search.groups()[0].get(2);
    let screen = search.screen.as_ptr();
    t.feed(b"a a\r\n");
    let status = t.search_status().unwrap();
    assert_eq!((status.count,status.current), (204,Some(99)));
    let search = t.search.as_ref().unwrap();
    assert_eq!(search.groups()[0].get(0),survivor);
    assert_eq!(search.screen.as_ptr(), screen);
    for _ in 0..210 {
        t.feed(b"a a\r\n");
        assert_eq!(t.search_status().unwrap().count, 204);
    }
    assert_eq!(t.search_status().unwrap().current, None);
    assert!(t.search_jump_to_row(0));
    assert_eq!(t.search_status().unwrap().current, Some(1));
    t.resize(crate::Size::new(10,4));
    assert_eq!(t.search_status().unwrap().count, 204);
    t.feed(b"\x1b[?1049h");
    assert_eq!(t.search_status().unwrap().count, 0);
    t.feed(b"\x1b[?1049l");
    assert_eq!(t.search_status().unwrap().count, 204);
}

#[test]
fn long_literal_tail_rescans_only_the_overlap_and_keeps_nonoverlapping_matches() {
    let mut t = crate::Terminal::new(crate::Size::new(7,3), crate::Options { scrollback: 1000, ..Default::default() }, std::sync::Arc::new(|_| {}));
    t.feed(&[b'a';6000]);
    t.set_search("aaa",Default::default()).unwrap();
    t.feed(b"aa");
    assert_eq!(t.search_status().unwrap().count,2000);
    assert!(SCAN_ROWS.with(|n| n.get()) <= 5);
    for bytes in [b"a".as_slice(), b"\x1b[HaX", b"\x1b[3;6Haa", b"aaaaaaa", &[b'a';1700], b"\r\nab", b"\x1b[?1049haaaaaa", b"\x1b[?1049l"] {
        t.feed(bytes);
        t.search_status();
        let mut reference = Search::new(compile("aaa",Default::default()).unwrap());
        reference.refresh(&t.term);
        let search = t.search.as_ref().unwrap();
        let hits: Vec<_> = search.all().map(|s| ((s.start.0-search.scrolled,s.start.1),(s.end.0-search.scrolled,s.end.1))).collect();
        assert_eq!(hits,reference.all().map(|s| (s.start,s.end)).collect::<Vec<_>>());
    }
}

#[test]
fn round1_evicted_completed_wrap_rephases_literal_hits() {
    let mut t = crate::Terminal::new(crate::Size::new(4,2),crate::Options {scrollback:3,..Default::default()},std::sync::Arc::new(|_| {}));
    t.feed(b"aaaaaaaaaa\r\nb\r\nc");
    t.set_search("aaa",Default::default()).unwrap();
    t.feed(b"\r\nd");
    assert_eq!(t.search_status().unwrap().count,2);
    let s = t.search.as_ref().unwrap();
    assert_eq!(s.all().map(|m| (m.start.0-s.scrolled,m.start.1)).collect::<Vec<_>>(),[(-3,0),(-3,3)]);
}

#[test]
fn round1_evicted_dense_literal_bounds_refresh() {
    let mut t = crate::Terminal::new(crate::Size::new(80,24),crate::Options {scrollback:25000,..Default::default()},std::sync::Arc::new(|_| {}));
    t.feed(&vec![b'a';25024*80]);
    t.set_search("aaa",Default::default()).unwrap();
    for _ in 0..4 {
        t.feed(&[b'a';80]);
        assert_eq!(t.search_status().unwrap().count,25024*80/3);
        let rows = SCAN_ROWS.with(|n| n.get());
        assert!(rows <= 26,"{rows}");
        let s = t.search.as_ref().unwrap();
        for (i,span) in s.all().enumerate() {
            assert_eq!(span.start,(s.scrolled-25000+(3*i/80) as i64,3*i%80));
        }
    }
}

#[test]
fn round1_overview_skips_dense_rows_but_includes_wrapped_ends() {
    let mut s = Search::new(compile("a",Default::default()).unwrap());
    for line in -10000..0 {
        for col in 0..40 { s.history.push(Span { start:(line,col),end:(line,col) },80); }
    }
    ROW_PROBES.set(0);
    assert_eq!(s.collect_rows(-10000,10002),(0..10000).collect::<Vec<_>>());
    assert!(ROW_PROBES.get() < 50000,"{}",ROW_PROBES.get());
    s.history.trim((-3,0),(-2,39));
    s.history.push(Span {start:(-2,41),end:(-1,2)},80);
    s.screen.push(Span {start:(-1,4),end:(1,0)});
    s.screen.push(Span {start:(3,4),end:(3,5)});
    assert_eq!(s.collect_rows(-3,7),[0,1,2,3,4,6]);
}
