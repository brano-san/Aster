use super::*;

#[test]
fn dense_search_visits_only_matches_in_the_viewport() {
    let mut search = Search::new(compile("row", SearchOptions::default()).unwrap());
    search.history = (-100_000..0).map(|row| Span { start: (row, 0), end: (row, 2) }).collect();
    search.current = Some(search.history[50_000]);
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
