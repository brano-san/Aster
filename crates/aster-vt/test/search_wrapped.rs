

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
