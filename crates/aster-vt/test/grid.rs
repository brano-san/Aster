use super::{Flags, Scroll, Terminal};

pub fn check(terminal: &mut Terminal) {
    let size = terminal.size();
    let (offset, history) = (terminal.display_offset(), terminal.history());
    assert!(offset <= history, "view {offset} above history {history}");
    terminal.scroll(Scroll::Top);
    for row in 0..history + size.rows {
        let line = row as i64 - history as i64;
        let mut needs_spacer = false;
        terminal.visible_row(row, |cell| {
            let flags = cell.cell.flags;
            let wide = flags.contains(Flags::WIDE_CHAR);
            let spacer = flags.contains(Flags::WIDE_CHAR_SPACER);
            assert_eq!(spacer, needs_spacer, "wide pair at {line}:{}", cell.col);
            assert!(!(wide && spacer));
            if flags.contains(Flags::LEADING_WIDE_CHAR_SPACER) {
                assert_eq!(cell.col + 1, size.cols, "leading spacer at {line}:{}", cell.col);
                assert!(!wide && !spacer);
            }
            if flags.contains(Flags::WRAPLINE) { assert_eq!(cell.col + 1, size.cols, "wrap at {line}:{}", cell.col); }
            needs_spacer = wide;
        });
        assert!(!needs_spacer, "wide character at end of row {line}");
    }
    terminal.scroll(Scroll::Delta(offset as i32 - history as i32));
}
