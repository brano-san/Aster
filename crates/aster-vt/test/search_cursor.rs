

use super::*;
use crate::{Size,Options};
use std::sync::Arc;

#[test]
fn total_stream_cursor_yields_with_no_hit_and_stops_before_the_next_batch() {
    let mut t = Terminal::new(Size::new(4,4),Options { scrollback:100_000,..Default::default() },Arc::new(|_| {}));
    t.feed(&[b'x';4].repeat(100_000));
    let shared = FairMutex::new(t);
    let cancel = AtomicBool::new(false);
    let visited = std::cell::Cell::new(0);
    let mut cursor = Cursor::begin(&shared,"absent",Default::default(),None,&cancel,|part,_| {
        assert!(shared.try_lock_unfair().is_some());
        visited.set(visited.get()+part.cells.len());
    }).unwrap().unwrap();
    assert_eq!(cursor.advance(&shared,&cancel),Some(Update::Progress));
    assert_eq!(visited.get(),512);
    cancel.store(true,Ordering::Release);
    assert_eq!(cursor.advance(&shared,&cancel),None);
    assert_eq!(visited.get(),512);
    cancel.store(false,Ordering::Release);
    shared.lock().resize(Size::new(8,4));
    assert_eq!(cursor.advance(&shared,&cancel),Some(Update::Changed));
}

#[test]
fn total_stream_cursor_carries_match_state_across_batches_and_clips_commands() {
    let mut t = Terminal::new(Size::new(16,3),Default::default(),Arc::new(|_| {}));
    t.feed(b"\x1b]133;B\x07AtoZ\r\n\x1b]133;C\x07A");
    t.feed("界".repeat(4096).as_bytes());
    t.feed(b"Z\x1b]133;D;0\x07AZ");
    let id = t.marked_command_id(None).unwrap();
    let shared = FairMutex::new(t);
    let cancel = AtomicBool::new(false);
    let mut start = None;
    let mut cursor = Cursor::begin(&shared,"A.*Z",SearchOptions { regex:true,..Default::default() },Some(id),&cancel,move |part,hit| {
        for (i,c) in part.cells.iter().enumerate() {
            let point = (i64::from(part.start.line.0),part.start.column.0+i);
            if c.c == 'A' { start = Some(point); }
            if c.c == 'Z' {
                if let Some(first) = start.take() { hit(Span { start:first,end:point }); }
            }
        }
        if !part.wraps { start = None; }
    }).unwrap().unwrap();
    let mut steps = 0;
    while let Some(update) = cursor.advance(&shared,&cancel) {
        steps += 1;
        if update == Update::Complete { break; }
        assert_eq!(update,Update::Progress);
    }
    assert!(steps > 3);
    assert_eq!(shared.lock().search_status().unwrap().count,1);
}
