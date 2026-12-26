use super::*;
use crate::{Options, Size, Terminal};
use std::sync::Arc;

#[test]
fn decimal_percentages_respect_word_boundaries_and_range() {
    for (input, expected) in [
        ("45%", Some(45)), ("(45.5%)", Some(46)), ("100%", Some(100)), ("0.1%", Some(0)), ("1000%", None),
        ("-1%", None), ("100.1%", None), ("v45%", None), ("45%word", None), ("2..3%", None), ("done 9.5% ", Some(10)),
    ] {
        let mut t = Terminal::new(Size::new(8, 3), Options::default(), Arc::new(|_| {}));
        for byte in input.bytes() { t.feed(&[byte]); }
        assert_eq!(t.progress().map(|p| p.percent), expected, "{input}");
    }
}

#[test]
fn expiry_explicit_reports_prompt_and_alternate_screen_control_progress() {
    let mut t = Terminal::new(Size::new(20, 3), Options::default(), Arc::new(|_| {}));
    t.feed(b"20%\r");
    let due = t.progress_deadline().unwrap();
    assert!(!t.expire_progress(due - Duration::from_millis(1)));
    assert!(t.expire_progress(due));
    assert_eq!(t.progress(), None);
    t.feed(b"\x1b]9;4;1;70\x07\r30%");
    assert_eq!(t.progress().unwrap().percent, 70);
    assert_eq!(t.progress_deadline(), None);
    t.progress.explicit(t.progress(), Instant::now() - Duration::from_secs(16));
    t.feed(b"\r40%");
    assert_eq!(t.progress().unwrap().percent, 40);
    t.feed(b" 50%\x1b]133;A\x07\x1b[?1049h60%\x1b[?1049l");
    assert_eq!(t.progress(), None);
    t.set_detect_progress(false);
    t.feed(b" 90%");
    assert_eq!(t.progress(), None);
    t.feed(b"\x1b]9;4;1;20\x07");
    assert_eq!(t.progress().unwrap().percent, 20);
}

#[test]
fn prompt_echo_never_reports_progress_before_command_output() {
    let mut t = Terminal::new(Size::new(32, 3), Options::default(), Arc::new(|_| {}));
    t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07echo 50%");
    assert_eq!(t.progress(), None);
    t.feed(b"\r\n\x1b]133;C\x07download 40%\rdownload 65%");
    assert_eq!(t.progress().unwrap().percent, 65);
    t.feed(b"\rdownload 89%\r");
    assert_eq!(t.progress().unwrap().percent, 89);
}

#[test]
fn percentages_above_the_final_cursor_row_do_not_count() {
    let mut t = Terminal::new(Size::new(32, 3), Options::default(), Arc::new(|_| {}));
    t.feed(b"filesystems\r\nvol1 55% /\r\nvol2 78% /data\r\n");
    assert_eq!(t.progress(), None);
    t.feed(b"done 75%\x1b[1A");
    assert_eq!(t.progress(), None);
    t.feed(b"\r20%");
    assert_eq!(t.progress().unwrap().percent, 20);
    t.feed(b"\r\n");
    assert_eq!(t.progress(), None);
}

#[test]
fn wrapped_fraction_uses_at_most_forty_eight_bytes() {
    for (digits,expected) in [(45,Some(8)),(46,None)] {
        let mut t = Terminal::new(Size::new(8,3),Options::default(),Arc::new(|_| {}));
        t.feed(format!("7.5{}%", "0".repeat(digits)).as_bytes());
        assert_eq!(t.progress().map(|p| p.percent),expected);
        t.feed(b"word");
        assert_eq!(t.progress(),None);
    }
}

#[test]
fn a_held_full_reset_keeps_progress_reported_after_it() {
    let percent = |parts: &[&[u8]]| {
        let mut t = Terminal::new(Size::new(20, 3), Options::default(), Arc::new(|_| {}));
        for part in parts { t.feed(part); }
        t.progress().map(|p| p.percent)
    };
    assert_eq!(percent(&[b"\x1b[?2026h\x1bc", b"\x1b]9;4;1;70\x07", b"\x1b[?2026l"]), Some(70));
    assert_eq!(percent(&[b"\x1b[?2026h\x1bc\x1b]9;4;1;70\x07\x1b[?2026l"]), Some(70));
    assert_eq!(percent(&[b"\x1b[?2026h\x1b]9;4;1;70\x07\x1bc\x1b[?2026l"]), None);
    assert_eq!(percent(&[b"\x1b[?2026h", b"\x1b]9;4;1;70\x07", b"\x1bc", b"\x1b[?2026l"]), None);
    assert_eq!(percent(&[b"\x1b[?2026h\x1b", b"c\x1b]9;4;1;70\x07\x1b[?2026l"]), Some(70));
    assert_eq!(percent(&[b"\x1b]9;4;1;70\x07\x1b[?2026h\x1bc\x1b[?2026l"]), None);
    assert_eq!(percent(&[b"\x1b[?2026h\x1bc\x1b]9;4;1;70\x07\x1b[?2026l\x1bc"]), None);
    assert_eq!(percent(&[b"\x1b[?2026h\x1b]9;4;1;70\x07", b"\x1b[?2026l", b"\x1bc"]), None);
}

#[test]
fn a_progress_report_leaves_an_ordinary_frame_held() {
    let mut t = Terminal::new(Size::new(20, 3), Options::default(), Arc::new(|_| {}));
    t.feed(b"\x1b[?2026h\x1b[2J\x1b[Hframe\x1b]9;4;1;70\x07 rest\x1b[?1049h");
    assert_eq!((t.progress().map(|p| p.percent), t.screen_text().as_str()), (Some(70), ""));
    t.feed(b"\x1b[?2026l");
    assert_eq!(t.progress().map(|p| p.percent), Some(70));
}
