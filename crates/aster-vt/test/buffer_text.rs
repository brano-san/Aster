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

#[test]
fn full_history_uses_exact_scroll_distance_and_rejects_replaced_middle() {
    let mut t = Terminal::new(Size::new(4, 4), crate::Options { scrollback: 80, ..Default::default() }, Arc::new(|_| {}));
    for _ in 0..90 { t.feed(b"x\r\n"); }
    t.feed(b"abcdefghi");
    let mut regex = crate::search::compile("abcdefghi", Default::default()).unwrap();
    let hits = t.buffer_matches(&mut regex, -80, 3, 1, None);
    assert_eq!(hits.len(), 1);
    let mut changed = t.blank_for_replay(t.size());
    changed.feed(b"abcdefghi");
    let earlier = changed.buffer_matches(&mut regex, 0, 3, 1, None);
    changed.feed(b"\x1b[2;1HX");
    assert!(!changed.reveal_buffer_match(&earlier[0], None));
    for _ in 0..40 { t.feed(b"\r\nx"); }
    assert!(t.reveal_buffer_match(&hits[0], None));
    assert_eq!(t.selection_text().as_deref(), Some("abcdefghi"));
}

#[test]
fn command_hits_reuse_only_identical_row_ranges() {
    let mut t = Terminal::new(Size::new(8,3), Default::default(), Arc::new(|_| {}));
    t.feed(b"aaaaaaaaaabb");
    let start = crate::Point::new(crate::Line(0),crate::Column(0));
    let end = crate::Point::new(crate::Line(1),crate::Column(4));
    let mut re = crate::search::compile("aaa",Default::default()).unwrap();
    let hits = t.buffer_matches(&mut re,0,1,160,Some((start,end)));
    assert_eq!(hits.len(),3);
    assert_eq!(hits[0].text,hits[1].text);
    assert_eq!(hits[2].end_line,1);
    t.feed(b"\x1b[2;1Hx");
    assert!(t.reveal_buffer_match(&hits[0],None));
    assert!(!t.reveal_buffer_match(&hits[2],None));
}

#[test]
fn unscoped_short_matches_do_not_retain_full_row_capacity() {
    let mut t = Terminal::new(Size::new(4096,4),Default::default(),Arc::new(|_| {}));
    t.feed(&b"x\r\n".repeat(160));
    let mut re = crate::search::compile("x",Default::default()).unwrap();
    let hits = t.buffer_matches(&mut re,-160,3,160,None);
    assert_eq!(hits.len(),160);
    assert!(hits.iter().all(|h| h.text=="x"));
    assert_eq!(hits.iter().map(|h| h.text.capacity()).sum::<usize>(),160);
    assert!(t.reveal_buffer_match(&hits[0],None));
}

#[test]
fn compact_matches_skip_row_copies_and_defer_masked_previews() {
    let mut t = Terminal::new(Size::new(4096,3),Default::default(),Arc::new(|_| {}));
    t.feed(&[b'a';4096]);
    t.feed(b"bb\r\nother");
    let scope = (crate::Point::new(crate::Line(0),crate::Column(0)),crate::Point::new(crate::Line(2),crate::Column(5)));
    let mut re = crate::search::compile("a",Default::default()).unwrap();
    let full = t.filtered_command_matches(&mut re,0..=2,160,scope,Default::default());
    let saved = t.compact_command_matches(&mut re,0..=2,160,scope,Default::default(),false);
    assert_eq!(full.iter().map(|h| h.text.capacity()).sum::<usize>(),655360);
    assert_eq!(saved.len(),160);
    for (a,b) in saved.iter().zip(full) {
        assert_eq!(a.text.capacity(),0);
        assert_eq!(a.preview.as_ref().unwrap().text,b.preview.unwrap().text);
    }
    let mut re = crate::search::compile("abb",Default::default()).unwrap();
    let hits = t.compact_command_matches(&mut re,0..=2,160,scope,Default::default(),true);
    assert_eq!(hits.len(),1);
    let hit = &hits[0];
    assert!(hit.preview.is_none() && hit.highlight && hit.text.capacity()==0);
    assert!(t.reveal_buffer_match(hit,None));
    assert_eq!(t.selection_text().as_deref(),Some("abb"));
    let context = t.compact_command_matches(&mut re,0..=2,160,scope,super::OutputFilter {invert:false,context:1},true);
    assert_eq!(context.iter().map(|h| h.highlight).collect::<Vec<_>>(),[true,true,false]);
    assert!(context.iter().all(|h| h.preview.is_none() && h.text.capacity()==0));
}
