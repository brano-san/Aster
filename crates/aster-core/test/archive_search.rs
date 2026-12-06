use super::*;
use aster_vt::{Options, Size, Terminal};

#[test]
fn archived_search_indexes_multiple_occurrences_and_opens_at_the_matching_line() {
    let mut vt = Terminal::new(Size::new(32, 2), Options { scrollback: 0, ..Default::default() }, Arc::new(|_| {}));
    vt.archive_limit(1);
    vt.feed(b"no\r\nOLD old\r\nnewer\r\nnow\r\nend");
    let hits = Hits::scan(vt.archive_snapshot(), "old", Default::default(), &AtomicBool::new(false)).unwrap();
    assert_eq!(hits.count, 2);
    vt.feed(b"\r\n1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8\r\n9\r\nend");
    let snapshot = vt.archive_snapshot();
    let excerpt = context(&snapshot, 9).unwrap();
    assert_eq!(excerpt.lines().nth(5), Some("5"));
    assert_eq!(hits.line(0), Some(1));
    assert_eq!(hits.line(1), Some(1));
    assert!(context(&hits.snapshot, 1).unwrap().starts_with("no\nOLD old\nnewer"));
}
