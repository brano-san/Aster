use super::*;
use std::sync::Arc;

#[test]
fn visible_text_matches_wrapped_wide_and_combining_coordinates() {
    let mut vt = Terminal::new(aster_vt::Size::new(10, 4), Default::default(), Arc::new(|_| {}));
    let mut line = VisibleText::default();
    for text in ["abcdefghijklmnopqr", "😀a\u{0301}b界 xyzabc界", "012345678界", ""] {
        vt.feed(b"\x1b[H\x1b[2J");
        vt.feed(text.as_bytes());
        let mut first = 0;
        for reference in vt.visible_logical_lines() {
            let end = line.read(&vt, first);
            assert_eq!(line.text, reference.text);
            if text.is_ascii() { assert!(line.cells.is_empty()); }
            for (i, &point) in reference.cells.iter().enumerate() {
                assert_eq!(line.position(point.0, point.1), reference.cells.iter().position(|&p| p == point));
                assert_eq!(line.segments(i, reference.cells.len()), crate::links::segments(&reference.cells, i, reference.cells.len()));
            }
            line.containing(&vt, end - 1);
            assert_eq!(line.text, reference.text);
            first = end;
        }
    }
}
