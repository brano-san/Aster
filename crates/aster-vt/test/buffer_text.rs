use crate::{Size, Terminal};
use std::sync::Arc;

#[test]
fn hyperlink_lookup_returns_the_id_and_visible_parts_of_a_wrapped_link() {
    let mut t = Terminal::new(Size::new(6, 3), Default::default(), Arc::new(|_| {}));
    t.feed(b"xx\x1b]8;id=guide;https://guide.test\x07abcdef\x1b]8;;\x07z");
    let link = t.hyperlink_at(1, 0).unwrap();
    assert_eq!(link.id, "guide");
    assert_eq!(link.uri, "https://guide.test");
    assert_eq!(link.segments, [(0, 2, 6), (1, 0, 2)]);
    for (row, col) in [(0, 0), (1, 2), (3, 0), (0, 6)] {
        assert!(t.hyperlink_at(row, col).is_none());
    }
}
