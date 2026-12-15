

use super::*;
use std::sync::Arc;

#[test]
fn total_selection_cursor_reuses_query_across_turns_directions_and_wrap() {
    let mut t = Terminal::new(crate::Size::new(80,4),Default::default(),Arc::new(|_| {}));
    t.feed("q".repeat(8190).as_bytes());
    t.feed("界hit".as_bytes());
    t.feed("q".repeat(16000).as_bytes());
    t.feed("界hit".as_bytes());
    for query in ["界hit","hit","missing"] {
        let mut prepared = Prepared::new(query).unwrap();
        for backwards in [false,true] {
            for (row,col) in [(t.buffer_lines().0,0),(-90,16),(2,79)] {
                let mut cursor = prepared.cursor(&t,row,col,backwards);
                let found = loop {
                    match cursor.step(&t) {
                        Step::Pending => continue,
                        Step::Found(p) => break Some(p),
                        Step::Absent => break None,
                        Step::Changed => panic!(),
                    }
                };
                assert_eq!(found,t.selection_search(query,row,col,backwards),"{query} {row} {backwards}");
            }
        }
    }
    let mut prepared = Prepared::new("absent").unwrap();
    let mut cursor = prepared.cursor(&t,0,0,false);
    assert_eq!(cursor.step(&t),Step::Pending);
    t.feed(b"new");
    assert_eq!(cursor.step(&t),Step::Changed);
}
