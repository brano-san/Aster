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
fn fixture_replay_releases_live_terminal() {
    let mut term = Terminal::new(Size::new(32, 4), Options::default(), Arc::new(|_| {}));
    assert!(term.enable_fixture_recording());
    term.feed_saved_output(b"public ");
    term.protect_input(b"hidden-value");
    term.feed_session_output(b"hidden-value!");
    let shared = crate::FairMutex::new(term);
    let mut live = None;
    let fixture = Fixture::capture_shared(&shared, Some(|bytes: &mut [u8]| {
        assert_eq!(bytes, b"public <secret>");
        bytes[..6].fill(b'*');
        let mut guard = shared.try_lock_unfair().expect("unlocked through replay");
        guard.feed(b"later");
        live = Some(guard);
    })).unwrap();
    assert!(live.unwrap().buffer_text().contains("hidden-value"));
    for chunks in Chunking::ALL {
        let replay = fixture.verify_and_replay(chunks).unwrap();
        assert_eq!(replay.screen_text().trim(), "****** <secret>");
    }
}

#[test]
fn fixture_checks_intermediate_limits_before_masking() {
    let mut term = Terminal::new(Size::new(12, 4), Options::default(), Arc::new(|_| {}));
    assert!(term.enable_fixture_recording());
    term.protect_input(b"hidden-value");
    term.resize(Size::new(1025, 4));
    term.resize(Size::new(12, 4));
    let shared = crate::FairMutex::new(term);
    let result = Fixture::capture_shared(&shared, Some(|_: &mut [u8]| { panic!("invalid draft reached masking"); }));
    assert!(matches!(result, Err(crate::fixture::FixtureError::Invalid("grid dimensions"))));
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

#[test]
fn fixture_replays_forced_clusters_and_policy_changes() {
    for initial in [false, true] {
        let mut term = Terminal::new(Size::new(32, 6), Options::default(), Arc::new(|_| {}));
        term.force_graphemes(initial);
        assert!(term.enable_fixture_recording());
        for _ in 0..8192 { term.force_graphemes(initial); }
        term.feed("👩‍💻\r\n".as_bytes());
        term.force_graphemes(!initial);
        term.feed("👩‍💻\r\n".as_bytes());
        term.force_graphemes(true);
        let mut term = term.next_session(Options::default(), Arc::new(|_| {}), None);
        term.feed("👩‍💻".as_bytes());
        assert_eq!(term.cursor().col, 2);
        let json = term.capture_fixture().unwrap().to_json().unwrap();
        let mut value: serde_json::Value = serde_json::from_slice(&json).unwrap();
        assert_eq!(value["version"], 2);
        assert_eq!(value["initial_forced"], initial);
        let fixture = Fixture::from_json(&json).unwrap();
        for chunks in Chunking::ALL { fixture.verify(chunks).unwrap(); }
        value.as_object_mut().unwrap().remove("initial_forced");
        assert!(Fixture::from_json(&serde_json::to_vec(&value).unwrap()).is_err());
        value["version"] = 1.into();
        assert!(Fixture::from_json(&serde_json::to_vec(&value).unwrap()).is_err());
        term.protect_input(b"hidden-value");
        let shared = crate::FairMutex::new(term);
        let masked = Fixture::capture_shared(&shared, Some(|bytes: &mut [u8]| assert!(!bytes.is_empty()))).unwrap();
        for chunks in Chunking::ALL {
            assert_eq!(masked.verify_and_replay(chunks).unwrap().cursor().col, 2);
        }
    }
}

#[test]
fn fixture_keeps_v1_without_forced_clusters() {
    let mut term = Terminal::new(Size::new(12, 4), Options::default(), Arc::new(|_| {}));
    assert!(term.enable_fixture_recording());
    term.force_graphemes(false);
    term.feed(b"plain");
    let bytes = term.capture_fixture().unwrap().to_json().unwrap();
    let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(value["version"], 1);
    assert!(value.get("initial_forced").is_none());
    Fixture::from_json(&bytes).unwrap().verify(Chunking::Captured).unwrap();
}
