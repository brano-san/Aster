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
