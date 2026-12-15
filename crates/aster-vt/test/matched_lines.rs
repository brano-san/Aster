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

#[test]
fn osc_appends_observe_once_and_flush_before_overwrite_or_screen_change() {
    let mut t = Terminal::new(Size::new(120,24),Options::default(),Arc::new(|_| {}));
    let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = calls.clone();
    t.watch_appended_lines(Arc::new(move |s| {
        seen.lock().unwrap().push(s.len());
        s.match_indices("hit").map(|(start,_)| Hit { rule:"rule".into(),start,collect:true,notify:true }).collect()
    }));
    t.feed(&b"x\x1b]8;;\x07".repeat(1024));
    assert_eq!(*calls.lock().unwrap(),[1024]);
    t.feed(b"\r\nhit\x1b]8;;\x07\rzzz\r\nhit\x1b]8;;\x07\x1b[?1049h");
    assert_eq!(t.collected_lines().count(),2);
    assert_eq!(t.take_match_notifications().len(),1);
    t.feed(b"\x1b[?1049l");
    t.feed(b"\r\nmiss");
    assert!(t.matched_lines.as_ref().unwrap().last.is_empty());
}

#[test]
fn watch_osc_boundaries_are_independent_of_chunking() {
    for (begin,end,label) in [
        ("hit","x","hit"),("hit","\x1b#8","hit"),("\x1b[2;1Hhit","\x1b[1;3r","hit"),("\x1b[?7lXhit","z","Xhit"),
    ] {
        let bytes = format!("{begin}\x1b]8;;\x07{end}");
        for cut in 0..=bytes.len() {
            let mut t = Terminal::new(Size::new(4,3),Options::default(),Arc::new(|_| {}));
            let matcher: Matcher = Arc::new(move |s| if s == label { vec![Hit { rule:"rule".into(), start:0, collect:true, notify:true }] } else { Vec::new() });
            if end != "x" && cut % 2 == 0 { t.watch_appended_lines(matcher); } else { t.watch_lines(Some(matcher)); }
            t.feed(&bytes.as_bytes()[..cut]);
            t.feed(&bytes.as_bytes()[cut..]);
            assert_eq!(t.collected_lines().count(),1,"{cut} {end:?}");
            assert_eq!(t.take_match_notifications()["rule"].as_ref(),label);
        }
    }
}

#[test]
fn announcement_and_observer_share_one_clean_collection_per_line() {
    let mut t = Terminal::new(Size::new(80,4),Options::default(),Arc::new(|_| {}));
    t.watch_lines(Some(Arc::new(|s| { assert!(!s.contains("hidden")); Vec::new() })));
    t.announce_lines(true);
    super::COLLECTIONS.set(0);
    for _ in 0..3 {
        t.feed(&b"abcdefghij\r\n".repeat(80));
        assert_eq!(t.take_announcement().chars().count(),500);
    }
    assert_eq!(super::COLLECTIONS.get(),240);
    t.protect_input(b"hidden");
    t.feed_session_output(b"hidden\r\n");
    assert_eq!(t.take_announcement(),"<secret>");
    t.feed(b"\x1b]133;A\x07");
    t.watch_lines(None);
    t.feed(b"only\r\n");
    assert_eq!(t.take_announcement(),"only");
}
