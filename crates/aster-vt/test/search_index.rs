use super::*;
use std::sync::Arc;

#[test]
fn visible_matches_arrive_first_and_final_rows_equal_synchronous_search() {
    let mut term = Terminal::new(Size::new(8, 4), Default::default(), Arc::new(|_| {}));
    for _ in 0..127 { term.feed(b"hit\r\n"); }
    term.feed(b"1234567hit\r\n");
    for _ in 0..20 { term.feed(b"hit\r\n"); }
    let options = SearchOptions::default();
    term.set_search("hit", options).unwrap();
    let expected = term.search_overview().unwrap().rows;
    term.clear_search();
    let term = FairMutex::new(term);
    let mut notices = Vec::new();
    run(&term, "hit", options, &AtomicBool::new(false), |update| {
        notices.push(update);
        if update == Update::Visible {
            let count = term.lock().search_status().unwrap().count;
            assert!((1..=4).contains(&count));
        }
    });
    assert_eq!(notices.first(), Some(&Update::Visible));
    assert_eq!(notices.last(), Some(&Update::Complete));
    assert_eq!(term.lock().search_overview().unwrap().rows, expected);
}

#[test]
fn command_search_clips_shared_rows_and_stays_scoped_after_output() {
    let mut term = Terminal::new(Size::new(40, 4), Default::default(), Arc::new(|_| {}));
    term.feed(b"\x1b]133;B\x07hit \x1b]133;C\x07hit hit\x1b]133;D;0\x07 hit");
    let id = term.marked_command_id(None).unwrap();
    let term = FairMutex::new(term);
    run_scoped(&term, "hit", Default::default(), &AtomicBool::new(false), Some(id), |_| {});
    assert_eq!(term.lock().search_status().unwrap().count, 2);
    term.lock().feed(b"\r\nhit");
    assert_eq!(term.lock().search_status().unwrap().count, 2);
}

#[test]
fn changing_the_buffer_after_the_preview_requests_a_fresh_index() {
    let term = FairMutex::new(Terminal::new(Size::new(12, 3), Default::default(), Arc::new(|_| {})));
    let mut notices = Vec::new();
    run(&term, "key", Default::default(), &AtomicBool::new(false), |update| {
        notices.push(update);
        if update == Update::Visible { term.lock().feed(b"key"); }
    });
    assert_eq!(notices, [Update::Visible, Update::Changed]);
}
