use crate::fixture::{Chunking, Fixture};
use crate::{Options, Size, Terminal};
use std::sync::Arc;

#[test]
fn committed_fixtures_replay_across_chunk_boundaries() {
    for (name, json) in [
        (
            "split OSC 133",
            include_bytes!("fixtures/split-osc-133.json").as_slice(),
        ),
        ("reflow", include_bytes!("fixtures/reflow.json").as_slice()),
        (
            "restored command history",
            include_bytes!("fixtures/restored-commands.json").as_slice(),
        ),
    ] {
        let fixture = Fixture::from_json(json).unwrap_or_else(|err| panic!("{name}: {err}"));
        for chunking in Chunking::ALL {
            fixture
                .verify(chunking)
                .unwrap_or_else(|err| panic!("{name}, {chunking:?}: {err}"));
        }
    }
}

#[test]
fn fixture_capture_is_opt_in_and_replays_screen_after_a_session_change() {
    let mut terminal = Terminal::new(Size::new(6, 3), Options::default(), Arc::new(|_| {}));
    assert!(terminal.capture_fixture().is_err());
    assert!(terminal.enable_fixture_recording());
    terminal.feed_saved_output(b"saved line\r\n");
    terminal.resize(Size::new(10, 4));
    terminal.feed("\x1b[31me\u{301}界\x1b[0m\r\n".as_bytes());
    let mut terminal = terminal.next_session(Options::default(), Arc::new(|_| {}), None);
    terminal.feed(b"live");
    let json = terminal.capture_fixture().unwrap().to_json().unwrap();
    let fixture = Fixture::from_json(&json).unwrap();
    for chunking in Chunking::ALL {
        fixture.verify(chunking).unwrap();
    }
}

#[test]
fn live_resize_erases_only_an_opted_in_prompt_and_replays_both_directions() {
    for (width, eligible, mode, transport_repaints) in [
        (8, true, "", false), (24, true, "", false), (8, false, "", false),
        (8, true, "\x1b]133;C\x07", false), (24, true, "\x1b[?1049h", false),
        (24, true, "", true), (24, true, "\x1b[2A", false),
    ] {
        let mut t = Terminal::new(Size::new(15, 5), Options::default(), Arc::new(|_| {}));
        t.set_transport_repaints(transport_repaints);
        assert!(t.enable_fixture_recording());
        let flag = if eligible { ";redraw=1" } else { "" };
        t.feed(format!("first\r\nsecond\r\nthird\r\nfourth\r\nfifth\r\n\x1b]133;A{flag}\x07$ \x1b]133;B\x07input{mode}").as_bytes());
        t.resize_session(Size::new(width, 5));
        if mode.contains("1049") { t.feed(b"\x1b[?1049l"); }
        let text = t.tail_lines(50).join("\n");
        assert!(text.contains("first") && text.contains("fifth"), "{text:?}");
        assert_eq!(text.contains("input"), !eligible || !mode.is_empty() || transport_repaints, "{text:?}");
        let fixture = t.capture_fixture().unwrap();
        for chunking in Chunking::ALL { fixture.verify(chunking).unwrap(); }
    }
}

#[test]
fn relative_prompt_redraw_after_resize_preserves_previous_output() {
    for prompt in ["top\r\n$ \x1b]133;B\x07abc", "$ \x1b]133;B\x07abcdefghijk"] {
        for width in [9, 20] {
            let mut t = Terminal::new(Size::new(12, 8), Options::default(), Arc::new(|_| {}));
            assert!(t.enable_fixture_recording());
            t.feed(b"first\r\nsecond\r\n");
            let repaint = format!("\x1b]133;A;redraw=1\x07{prompt}");
            t.feed(repaint.as_bytes());
            let cursor = t.cursor();
            t.resize_session(Size::new(width, 8));
            assert_eq!((t.cursor().line, t.cursor().col), (cursor.line, cursor.col));
            t.feed(b"\x1b[A\r\x1b[J");
            t.feed(repaint.as_bytes());
            let screen = t.tail_lines(16).concat();
            let expected = if prompt.starts_with("top") { "firstsecondtop$ abc" } else { "firstsecond$ abcdefghijk" };
            assert_eq!(screen, expected);
            let fixture = t.capture_fixture().unwrap();
            for chunking in Chunking::ALL { fixture.verify(chunking).unwrap(); }
        }
    }
}

#[test]
fn fixture_capture_rejects_missing_prefixes() {
    let mut terminal = Terminal::new(Size::new(10, 3), Options::default(), Arc::new(|_| {}));
    terminal.feed(b"already running");
    assert!(!terminal.enable_fixture_recording());
    assert!(terminal.capture_fixture().is_err());

    let mut terminal = Terminal::new(Size::new(10, 3), Options::default(), Arc::new(|_| {}));
    assert!(terminal.enable_fixture_recording());
    terminal.feed(&vec![b'x'; 1024 * 1024 + 1]);
    assert!(terminal.capture_fixture().is_err());
}

#[test]
fn invalid_fixture_metadata_is_rejected_before_replay() {
    let valid = include_str!("fixtures/reflow.json");
    for (original, invalid) in [
        ("\"version\": 1", "\"version\": 99"),
        ("\"cols\": 4", "\"cols\": 1"),
        ("\"cols\": 8", "\"cols\": 4294967295"),
        ("62636465666768", "6263646566676g"),
        ("\"col\": 7", "\"col\": 8"),
    ] {
        assert!(valid.contains(original));
        assert!(Fixture::from_json(valid.replace(original, invalid).as_bytes()).is_err());
    }
}

#[test]
fn fixture_reports_screen_mismatch() {
    let text = include_str!("fixtures/reflow.json").replace("abcdefgh", "abcdxfgh");
    let fixture = Fixture::from_json(text.as_bytes()).unwrap();
    assert!(fixture
        .verify(Chunking::Bytewise)
        .unwrap_err()
        .to_string()
        .contains("row 1"));
}
