use super::*;

#[test]
fn an_echo_remains_on_the_live_screen_but_is_absent_from_recording_and_capture() {
    let mut term = crate::Terminal::new(crate::Size::new(32, 4), Default::default(), std::sync::Arc::new(|_| {}));
    assert!(term.enable_fixture_recording());
    term.protect_input(b"hidden-value");
    assert!(term.feed_session_output(b"hidden-").is_empty());
    assert_eq!(term.feed_session_output(b"value!").as_ref(), b"<secret>!");
    assert!(term.buffer_text().contains("hidden-value"));
    term.inspect(true);
    term.feed(b"\x1b]2;hidden-value\x07");
    assert!(term.inspection_log().any(|entry| entry.contains("<secret>")));
    assert!(term.inspection_log().all(|entry| !entry.contains("hidden-value")));
    let fixture = term.capture_fixture().unwrap();
    let clean = fixture.verify_and_replay(crate::fixture::Chunking::Bytewise).unwrap();
    assert!(!clean.buffer_text().contains("hidden-value"));
    assert!(clean.buffer_text().contains("<secret>"));
}

#[test]
fn split_echoes_and_overlapping_prefixes_are_masked_in_diagnostic_streams() {
    let mut filter = ProtectedOutput::default();
    filter.protect(b"ababc");
    filter.protect(b"abcd\r\nprivate");
    let mut output = Vec::new();
    for &byte in b"ababaq abc ababc private abcd!" {
        output.extend(filter.filter(&[byte]));
    }
    assert_eq!(output, b"ababaq abc <secret> <secret> <secret>!");
}
