use super::*;
use aster_vt::{Options, Size, Terminal};

#[test]
fn archived_search_indexes_multiple_occurrences_and_opens_at_the_matching_line() {
    let mut vt = Terminal::new(Size::new(32, 2), Options { scrollback: 0, ..Default::default() }, Arc::new(|_| {}));
    vt.archive_limit(1);
    vt.feed(b"no\r\nOLD old\r\nnewer\r\nnow\r\nend");
    let hits = Hits::scan(vt.archive_snapshot(), "old", Default::default(), &AtomicBool::new(false)).unwrap();
    assert_eq!(hits.count, 2);
    assert_eq!(hits.line(0), Some(1));
    assert_eq!(hits.line(1), Some(1));
    assert!(context(&hits.snapshot, 1).unwrap().starts_with("OLD old\nnewer"));
}
