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

#[test]
fn total_rulers_share_indices_and_refresh_view_selection_and_history() {
    use crate::{Size,Terminal,Scroll};
    use std::sync::Arc;
    let mut t = Terminal::new(Size::new(160,50),Default::default(),Arc::new(|_| {}));
    t.feed(&[b'x';8000]);
    t.set_search("x",Default::default()).unwrap();
    let mut out = t.visible_matches();
    assert_eq!(std::mem::size_of_val(&out[..]),8000 * std::mem::size_of::<VisibleMatch>());
    let ptr = out.as_ptr();
    let a = t.search_ruler().unwrap();
    t.search_step(true);
    let b = t.search_ruler().unwrap();
    assert!(Arc::ptr_eq(&a.index.rows,&b.index.rows));
    assert_eq!(a.index.version,b.index.version);
    t.visible_matches_into(&mut out);
    assert_eq!(out.as_ptr(),ptr);
    assert_eq!(out,t.visible_matches());
    t.feed(b"\r\nx");
    let c = t.search_ruler().unwrap();
    assert_ne!(a.index.version,c.index.version);
    t.scroll(Scroll::Top);
    let d = t.search_ruler().unwrap();
    assert_eq!(d.index.version,c.index.version);
    assert_ne!(d.viewport_start,c.viewport_start);
    t.resize(Size::new(120,50));
    assert_ne!(d.index.version,t.search_ruler().unwrap().index.version);
    t.clear_search();
    t.visible_matches_into(&mut out);
    assert!(out.is_empty());
    let mut search = Search::new(compile("x",Default::default()).unwrap());
    for row in -10_000..0 { search.history.push(Span { start:(row,0),end:(row,0) },80); }
    let old = search.overview(10_000,0,50);
    let index = search.ruler(10_000,0,50).index;
    assert_eq!(old.rows.len(),10_000);
    assert_eq!(old.rows,index.rows.as_ref());
    assert!(Arc::ptr_eq(&index.rows,&search.ruler(10_000,100,50).index.rows));
}

#[test]
fn total_failure_ruler_invalidates_on_insert_clear_and_alternate_screen() {
    let mut t = crate::Terminal::new(crate::Size::new(32,3),Default::default(),std::sync::Arc::new(|_| {}));
    let before = t.failure_ruler().unwrap();
    t.feed(b"\x1b]133;B\x07cmd\r\n\x1b]133;C\x07out\r\n\x1b]133;D;1\x07");
    let ruler = t.failure_ruler().unwrap();
    assert_ne!(ruler.version,before.version);
    assert_eq!(ruler.rows.as_ref(),t.failed_command_rows());
    assert!(std::sync::Arc::ptr_eq(&ruler.rows,&t.failure_ruler().unwrap().rows));
    t.feed(b"\x1b[?1049h");
    assert!(t.failure_ruler().is_none());
    t.feed(b"\x1b[?1049l\r\n\r\n\r\n");
    t.clear_history();
    assert!(t.failure_ruler().unwrap().rows.is_empty());
}

#[test]
fn total_bounded_refresh_requests_one_generation_after_complete_resize_and_long_output() {
    use crate::{FairMutex,Size,Terminal,search_index};
    use std::sync::{Arc,atomic::AtomicBool};
    let mut t = Terminal::new(Size::new(120,4),Default::default(),Arc::new(|_| {}));
    t.feed(&b"hit\r\n".repeat(1000));
    let shared = FairMutex::new(t);
    let search = || {
        let mut complete = false;
        search_index::run(&shared,"h.t",SearchOptions { regex:true,..Default::default() },&AtomicBool::new(false),|u| complete = u == search_index::Update::Complete);
        assert!(complete);
    };
    search();
    let mut t = shared.lock();
    assert_eq!(t.search_status_bounded().unwrap().unwrap().count,1000);
    t.resize(Size::new(112,4));
    SCAN_ROWS.set(0);
    let version = t.search_status_bounded().unwrap_err();
    assert_eq!(t.search_status_bounded(),Err(version));
    assert_eq!(SCAN_ROWS.get(),0);
    drop(t);
    search();
    let mut t = shared.lock();
    assert_eq!(t.search_status_bounded().unwrap().unwrap().count,1000);
    t.feed(&b"ab".repeat(1024*1024));
    SCAN_ROWS.set(0);
    assert!(t.search_status_bounded().is_err());
    assert_eq!(SCAN_ROWS.get(),0);
    assert_eq!(t.search_status().unwrap().count,1000);
    assert!(SCAN_ROWS.get()>10_000);
    t.feed(b"z");
    SCAN_ROWS.set(0);
    assert!(t.search_status_bounded().is_err());
    assert_eq!(SCAN_ROWS.get(),0);
    t.clear_history();
    assert!(t.search_status_bounded().is_err());
    t.clear_search();
    assert_eq!(t.search_status_bounded(),Ok(None));
}

#[test]
fn preview_discards_only_completed_end_rows() {
    let mut s = Search::new(compile("x",Default::default()).unwrap());
    let span = |y,x| Span { start:(y,x),end:(y,x) };
    s.add_chunk(History::default(),vec![span(0,0),span(0,1),span(2,0)],2,true);
    for (end,count) in [(-1,3),(0,1),(1,1),(2,0)] {
        s.add_chunk(History::default(),Vec::new(),end,false);
        assert_eq!(s.preview.len(),count);
    }
}

#[test]
fn preview_publication_checks_one_end_per_history_chunk() {
    let mut s = Search::new(compile("x",Default::default()).unwrap());
    let spans = (0..9600).map(|i| Span { start:(i/160,i as usize%160),end:(i/160,i as usize%160) }).collect();
    s.add_chunk(History::default(),spans,59,true);
    PREVIEW_CHECKS.set(0);
    for end in -490..0 { s.add_chunk(History::default(),Vec::new(),end,false); }
    assert_eq!(s.preview.len(),9600);
    assert_eq!(PREVIEW_CHECKS.get(),490);
}

fn found(t: &crate::Terminal, query: &str) -> Vec<(usize, usize, usize)> {
    let options = SearchOptions { regex: true, ..Default::default() };
    let mut search = Search::for_query(compile(query, options).unwrap(), query, options);
    search.refresh(&t.term);
    search.visible(t.history(), t.history() + t.size().rows, t.size().cols).iter().map(|m| (m.line, m.start, m.end)).collect()
}

fn screen(columns: usize, bytes: &str) -> crate::Terminal {
    let mut t = crate::Terminal::new(crate::Size::new(columns, 6), Default::default(), std::sync::Arc::new(|_| {}));
    t.feed(bytes.as_bytes());
    t
}

#[test]
fn hard_line_breaks_beside_wide_characters_do_not_hide_later_matches() {
    let t = screen(4, "xxxb\r\n界\r\nab界\r\nb界");
    assert_eq!(found(&t, "[ab]界"), [(2, 1, 4), (3, 0, 3)]);
    let t = screen(4, "xx界\r\nb界b\r\nx界b");
    assert_eq!(found(&t, "界?b"), [(1, 0, 1), (1, 1, 4), (2, 1, 4)]);
    let t = screen(4, "xxxb\r\n界\r\nab界\r\nb界");
    let options = SearchOptions { regex: true, ..Default::default() };
    assert_eq!(t.buffer_matches(&mut compile("[ab]界", options).unwrap(), 0, 5, 9, None).len(), 2);
    let t = screen(4, "ab界\r\nxxxb\r\n界");
    let mut query = crate::selection_search::Prepared::new("b界").unwrap();
    for backwards in [false, true] {
        assert_eq!(query.cursor(&t, 3, 0, backwards).step(&t), crate::selection_search::Step::Found(Point::new(Line(0), Column(1))), "{backwards}");
    }
}

#[test]
fn text_written_over_a_wrapped_wide_character_is_searchable() {
    for erase in ["\x1b[2;1H\x1b[K", "\x1b[2;1H\x1b[2K", "\x1b[2;1H\x1b[J", "\x1b[2;1H\x1b[2X", "\x1b[2;1H\x1b[M"] {
        let mut t = screen(4, &format!("xxx界{erase}ab"));
        assert_eq!(found(&t, "ab"), [(1, 0, 2)], "{erase:?}");
        t.set_search("ab", Default::default()).unwrap();
        assert_eq!(t.search_status().unwrap().count, 1, "{erase:?}");
        t.feed(b"\x1b[6;1H\n\nz");
        assert_eq!(t.search_status().unwrap().count, 1, "{erase:?}");
        assert_eq!(found(&t, "ab"), [(1, 0, 2)], "{erase:?}");
    }
    assert_eq!(found(&screen(4, "xxx界b"), "x界b"), [(0, 2, 4), (1, 0, 3)]);
}

#[test]
fn evicting_the_start_of_a_wrapped_line_updates_whole_word_matches_at_its_new_start() {
    let options = SearchOptions { whole_word: true, ..Default::default() };
    for (query, text, before, after) in [("ab", "xxxxab", 0, vec![(0, 0, 2)]), ("a a", "xxxxa a a", 1, vec![(0, 0, 3)]), ("a b", "xxxxa b a b", 1, vec![(0, 0, 3), (1, 0, 3)])] {
        let mut t = crate::Terminal::new(crate::Size::new(4, 2), crate::Options { scrollback: 3, ..Default::default() }, std::sync::Arc::new(|_| {}));
        t.feed(format!("{text}\r\n1").as_bytes());
        t.set_search(query, options).unwrap();
        t.feed(b"\r\n2");
        assert_eq!(t.search_status().unwrap().count, before, "{query}");
        let line = |t: &crate::Terminal| t.term.grid()[Line(-(t.history() as i32))][Column(0)].c;
        while line(&t) == 'x' { t.feed(b"\r\n3"); }
        t.search_status();
        let search = t.search.as_ref().unwrap();
        let hits: Vec<_> = search.visible(t.history(), t.history() + 2, 4).iter().map(|m| (m.line, m.start, m.end)).collect();
        assert_eq!(hits, after, "{query}");
    }
}
