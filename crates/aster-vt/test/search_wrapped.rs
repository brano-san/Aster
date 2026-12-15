

use super::*;
use crate::{Size,Terminal,Line};

#[test]
fn total_wrapped_map_tracks_wide_glyphs_and_releases_storage() {
    let mut t = Terminal::new(Size::new(4,3),Default::default(),std::sync::Arc::new(|_| {}));
    t.feed("abc界xy".as_bytes());
    let mut text = Wrapped::default();
    for row in 0..2 { text.push(row,&t.term.grid()[Line(row as i32)],None); }
    let mut hits = Vec::new();
    text.finish(4,&|s,hit| {
        assert_eq!(s,"abc界xy");
        hit(3..6);
        hit(6..8);
    },&AtomicBool::new(false),|s| hits.push(s));
    assert_eq!(hits,[Span { start:(0,3),end:(1,1) },Span { start:(1,2),end:(1,3) }]);
    assert_eq!(text.text.capacity()+text.widths.capacity(),0);
}

#[test]
fn isolated_rows_reset_coordinates_and_reuse_both_buffers() {
    let mut m = Wrapped::default();
    let mut saved = None;
    for line in 0..100 {
        m.isolated(line,&[('界',Flags::WIDE_CHAR), (' ',Flags::WIDE_CHAR_SPACER), ('x',Flags::empty())]);
        let cap = (m.text.capacity(),m.widths.capacity());
        assert_eq!(*saved.get_or_insert(cap),cap);
        let mut found = Vec::new();
        m.matches(3,&|s,hit| { assert_eq!(s,"界x"); hit(3..4); },&AtomicBool::new(false),|span| found.push(span));
        assert_eq!(found,[Span { start:(line,2),end:(line,2) }]);
        m.isolated(line,&[]);
        assert!(m.first().is_none());
    }
}
