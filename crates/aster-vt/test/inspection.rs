use super::*;
use crate::Size;
use std::sync::Arc;

#[test]
fn inspection_observes_events_only_while_open_and_retains_the_last_five_hundred() {
    let mut term = Terminal::new(Size::new(40, 4), Default::default(), Arc::new(|_| {}));
    term.feed(b"\x07");
    assert_eq!(term.inspection_log().count(), 0);
    term.inspect(true);
    term.feed(&[7; 510]);
    term.feed(b"\x1b[?2004h\x1b[?2004l\x1b]2;build\x07");
    term.resize(Size::new(44, 5));
    assert_eq!(term.inspection_log().count(), 500);
    let text = term.inspection_log().collect::<Vec<_>>().join("\n");
    for label in ["bell", "set", "reset", "title build", "OSC 2 build", "resize 44"] { assert!(text.contains(label), "{text}"); }
    term.inspect(false);
    assert_eq!(term.inspection_log().count(), 0);
}

#[test]
fn recording_cleans_split_clipboard_sequences_and_echoed_passwords_before_export() {
    let mut term = Terminal::new(Size::new(40, 4), Default::default(), Arc::new(|_| {}));
    term.inspect(true);
    term.toggle_inspection_recording();
    for b in b"A\x1b]52;c;c2VjcmV0\x1b\\B" { term.feed(&[*b]); }
    term.inspection_secret_input();
    term.feed(b"hunt");
    term.inspection_secret_input();
    term.feed(b"er2\r\nC");
    term.toggle_inspection_recording();
    term.feed(b"outside");
    assert_eq!(term.inspection_recording().unwrap(), b"A\x1b]52;;<clipboard>\x1b\\B<secret>\nC");
    assert!(term.inspection_log().all(|l| !l.contains("c2Vj")));
}

#[test]
fn utf8_continuation_does_not_start_a_clipboard_sequence() {
    let source = "\u{41d}52;\u{442}\u{435}\u{43a}\u{441}\u{442}";
    let mut cleaner = Cleaner::default();
    let mut bytes = Vec::new();
    for b in source.as_bytes() { cleaner.feed(&[*b], &mut bytes); }
    assert_eq!(bytes, source.as_bytes());
}

#[test]
fn an_escape_after_clipboard_data_preserves_the_next_sequence() {
    let mut cleaner = Cleaner::default();
    let mut bytes = Vec::new();
    cleaner.feed(b"\x1b]52;c;hidden\x1b", &mut bytes);
    cleaner.feed(b"[31mvisible", &mut bytes);
    assert_eq!(bytes, b"\x1b]52;;<clipboard>\x1b[31mvisible");
}

#[test]
fn clipboard_is_redacted_across_ignored_controls_and_recording_start() {
    for (before, during) in [
        (b"".as_slice(), b"\x1b\x00]5\x002;c;YWJj\x07".as_slice()),
        (b"\x1b", b"]52;c;YWJj\x07"),
        (b"\x1b]", b"52;c;YWJj\x07"),
    ] {
        let mut t = Terminal::new(Size::new(12,2), Default::default(), Arc::new(|_| {}));
        t.inspect(true);
        t.feed(before);
        t.toggle_inspection_recording();
        for b in during { t.feed(&[*b]); }
        t.feed(b"tail");
        let bytes = t.inspection_recording().unwrap();
        assert!(!bytes.windows(4).any(|s| s == b"YWJj"));
        assert!(bytes.ends_with(b"tail"));
        assert!(t.inspection_log().any(|e| e == "clipboard write"));
    }
}
