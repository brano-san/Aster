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
    t.feed(b"20%\r\n");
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
