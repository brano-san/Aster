use super::*;
use crate::{Options, Size};

#[test]
fn wrapped_matches_update_across_chunks_expire_on_eviction_and_keep_only_a_thousand() {
    let mut terminal = Terminal::new(Size::new(8, 3), Options { scrollback: 5, ..Options::default() }, Arc::new(|_| {}));
    terminal.watch_lines(Some(Arc::new(|text| text.match_indices("error").map(|(start, _)| Hit { rule: "error".into(), start, collect: true, notify: true }).collect())));
    terminal.feed(b"abcdeferror");
    terminal.feed(b" now\r\n");
    let first = terminal.collected_lines().next().unwrap().clone();
    assert_eq!(first.text.as_ref(), "abcdeferror now");
    assert_eq!(terminal.collected_lines().count(), 1);
    assert!(terminal.reveal_collected_line(first.id));
    for _ in 0..1010 { terminal.feed(b"error\r\n"); }
    assert_eq!(terminal.collected_lines().count(), LIMIT);
    assert!(!terminal.reveal_collected_line(first.id));
    assert_eq!(terminal.take_match_notifications().len(), 1);
    assert!(terminal.take_match_notifications().is_empty());
}
