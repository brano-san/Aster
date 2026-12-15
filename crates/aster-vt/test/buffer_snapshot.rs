

use super::*;
use std::cell::Cell;

#[test]
fn total_snapshot_shares_pages_and_never_joins_different_versions() {
    for protected in [false,true] {
        let mut t = Terminal::new(Size::new(80,4),Default::default(),Arc::new(|_| {}));
        t.archive_limit(1);
        if protected { t.protect_input(b"hidden"); }
        t.feed("hidden界\tabc".repeat(3000).as_bytes());
        let reference = t.protected_buffer_text();
        let shared = FairMutex::new(t);
        let calls = Cell::new(0);
        let capture = Terminal::buffer_snapshot(&shared,|| {
            calls.set(calls.get()+1);
            shared.try_lock_unfair().unwrap().scroll(crate::Scroll::Top);
            false
        }).unwrap();
        assert!(calls.get()>3);
        assert!(Arc::ptr_eq(&capture.pages,&capture.clone().pages));
        assert_eq!(capture.pages.concat(),reference);
        if protected { assert!(!reference.contains("hidden")); }
        let seen = Cell::new(0);
        assert!(Terminal::buffer_snapshot(&shared,|| {
            seen.set(seen.get()+1);
            if seen.get() == 3 { shared.lock().feed(b"new"); }
            false
        }).is_none());
        assert_eq!(seen.get(),3);
        assert_eq!(capture.pages.concat(),reference);
        assert!(Terminal::buffer_snapshot(&shared,|| true).is_none());
    }
}

#[test]
fn total_fragment_bounds_map_and_rejects_stale_coordinates() {
    let mut t = Terminal::new(Size::new(80,4),Default::default(),Arc::new(|_| {}));
    t.protect_input(b"hidden");
    t.feed("界".repeat(9000).as_bytes());
    let first = t.buffer_lines().0;
    let version = t.buffer_version();
    let part = t.buffer_fragment(version,first,usize::MAX,(first,1)..(first,2)).unwrap();
    assert!(part.wraps && !part.continued);
    assert_eq!(part.line.last,first+101);
    assert_eq!(part.line.text,"<secret>");
    assert_eq!(part.line.cells.len(),1);
    assert!(part.line.cells[0].private);
    assert_eq!(part.line.cells[0].columns,0..2);
    let next = t.buffer_fragment(version,first+102,1,(0,0)..(0,0)).unwrap();
    assert!(next.continued && next.line.cells.is_empty());
    t.resize(Size::new(40,4));
    assert!(t.buffer_fragment(version,first,1,(0,0)..(0,0)).is_none());
}
