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

#[test]
fn oversized_wrapped_lines_are_skipped_and_matching_resumes() {
    let mut t = Terminal::new(Size::new(80, 3), Options::default(), Arc::new(|_| {}));
    t.watch_lines(Some(Arc::new(|s| if s.is_empty() { Vec::new() } else {
        vec![Hit { rule: "rule".into(), start: 0, collect: true, notify: true }]
    })));
    t.feed(&vec![b'a'; 70000]);
    assert_eq!(t.collected_lines().count(), 0);
    t.feed(b"\r\nshort");
    assert_eq!(t.collected_lines().next().unwrap().text.as_ref(), "short");
}

#[test]
fn revisiting_matches_across_id_wrap_skips_notifications_and_shares_text() {
    let mut t = Terminal::new(Size::new(8,3), Options::default(), Arc::new(|_| {}));
    t.watch_lines(Some(Arc::new(|text| text.match_indices(['a','b']).map(|(start,s)| Hit {
        rule: s.into(), start, collect: s == "a", notify: s == "b"
    }).collect())));
    t.matched_lines.as_mut().unwrap().next = u64::MAX - 1;
    t.feed(b"aba");
    t.feed(b"!");
    let entries: Vec<_> = t.collected_lines().collect();
    let first = entries[0];
    let second = entries[1];
    assert_eq!((first.id,second.id),(u64::MAX,1));
    assert_eq!(first.text.as_ref(),"aba!");
    assert!(Arc::ptr_eq(&first.text,&second.text));
    assert_eq!(entries.len(),2);
    assert_eq!(t.take_match_notifications().len(),1);
    for _ in 0..LIMIT { t.feed(b"\ra\r\n"); }
    t.feed(b"aba");
    t.feed(b"!");
    assert_eq!(t.collected_lines().count(),LIMIT);
    assert!(t.collected_lines().rev().take(2).all(|entry| entry.text.as_ref() == "aba!"));
}
