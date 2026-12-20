use super::{Flags, Terminal};

pub fn check(terminal: &Terminal) {
    let size = terminal.size();
    for line in 0..size.rows {
        let mut needs_spacer = false;
        terminal.visible_row(line, |cell| {
            let flags = cell.cell.flags;
            let wide = flags.contains(Flags::WIDE_CHAR);
            let spacer = flags.contains(Flags::WIDE_CHAR_SPACER);
            assert_eq!(spacer, needs_spacer, "wide pair at {line}:{}", cell.col);
            assert!(!(wide && spacer));
            if flags.contains(Flags::LEADING_WIDE_CHAR_SPACER) {
                assert_eq!(cell.col + 1, size.cols);
                assert!(!wide && !spacer);
            }
            needs_spacer = wide;
        });
        assert!(!needs_spacer, "wide character at end of row {line}");
    }
}
