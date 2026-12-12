use super::*;

#[test]
fn an_echo_remains_on_the_live_screen_but_is_absent_from_recording_and_capture() {
    let mut term = crate::Terminal::new(crate::Size::new(32, 4), Default::default(), std::sync::Arc::new(|_| {}));
    assert!(term.enable_fixture_recording());
    term.protect_input(b"hidden-value");
    assert_eq!(term.feed_session_output(b"hidden-").as_ref(), b"<secret>");
    assert!(term.feed_session_output(b"value!").is_empty());
    assert!(term.buffer_text().contains("hidden-value"));
    term.inspect(true);
    term.feed(b"\x1b]2;hidden-value\x07");
    assert!(term.inspection_log().all(|entry| !entry.contains("title")));
    assert!(term.inspection_log().all(|entry| !entry.contains("hidden-value")));
    let fixture = term.capture_fixture().unwrap();
    let clean = fixture.verify_and_replay(crate::fixture::Chunking::Bytewise).unwrap();
    assert!(!clean.buffer_text().contains("hidden-value"));
    assert!(clean.buffer_text().contains("<secret>"));
}

#[test]
fn split_echoes_and_overlapping_prefixes_are_masked_in_diagnostic_streams() {
    let mut filter = ProtectedOutput::default();
    filter.protect(b"ababcd");
    filter.protect(b"abcdxy\r\nprivate");
    let mut output = Vec::new();
    for &byte in b"ababaq abc ababcd private abcdxy!" {
        output.extend(filter.filter(&[byte]));
    }
    assert_eq!(output, b"ababaq abc <secret> <secret> <secret>!");
}

#[test]
fn bounded_text_preserves_an_unmatched_suffix() {
    let mut filter = ProtectedOutput::default();
    filter.protect(b"secret");
    assert_eq!(filter.clean_text("ls"), "ls");
    assert_eq!(filter.clean_text("my secret here"), "my <secret> here");
}

#[test]
fn an_idle_prompt_prefix_is_visible_in_a_snapshot() {
    let mut term = crate::Terminal::new(crate::Size::new(32, 4), Default::default(), std::sync::Arc::new(|_| {}));
    term.enable_fixture_recording();
    term.protected_output.get_or_insert_with(Default::default).protect(b"secret");
    term.feed_session_output(b"user@host s");
    let snapshot = term.capture_fixture().unwrap().verify_and_replay(crate::fixture::Chunking::Captured).unwrap();
    assert!(snapshot.buffer_text().contains("user@host s"));
    term.feed_session_output(b"ecret!");
    let snapshot = term.capture_fixture().unwrap().verify_and_replay(crate::fixture::Chunking::Captured).unwrap();
    assert!(snapshot.buffer_text().contains("user@host <secret>!"));
}

#[test]
fn colored_echo_is_withheld_until_newline_and_prompt() {
    let mut term = crate::Terminal::new(crate::Size::new(32, 4), Default::default(), std::sync::Arc::new(|_| {}));
    term.inspect(true);
    term.protect_input(b"secret");
    let mut ring = Vec::new();
    for piece in [b"s\x1b[32me".as_slice(), b"\x1b[0mcret\x1b]2;private-title\x07", b"\r\n", b"\x1b]133;A\x07ready"] {
        ring.extend_from_slice(&term.feed_session_output(piece));
    }
    assert_eq!(ring, b"<secret>ready");
    assert!(term.inspection_log().all(|e| !e.contains("private-title")));
    assert!(term.buffer_text().contains("secret"));
}

#[test]
fn debug_dump_masks_protected_screen_and_history_text() {
    let mut term = crate::Terminal::new(crate::Size::new(32, 2), Default::default(), std::sync::Arc::new(|_| {}));
    term.protect_input(b"hidden-value");
    term.feed(b"hidden-value\r\n\r\nhidden-value");
    let dump = term.debug_dump();
    assert!(!dump.contains("hidden-value"));
    assert_eq!(dump.matches("<secret>").count(), 2);
}

#[test]
fn short_lines_are_ignored_and_a_match_prompt_or_timeout_retires_each_value() {
    let mut filter = ProtectedOutput::default();
    filter.protect(b"1234\nsecret\n==");
    assert_eq!(filter.filter(b"1234 == secret secret "), b"1234 == <secret> secret ");
    filter.begin_echo(b"another");
    filter.filter(b"\n\x1b]133;A\x07");
    assert_eq!(filter.filter(b"another"), b"another");
    filter.protect(b"expired");
    assert_eq!(filter.filter_at(b"expired", Instant::now()+Duration::from_secs(61)), b"expired");
}

#[test]
fn expired_secret_cells_stay_private_while_new_identical_text_is_exported() {
    let mut term = crate::Terminal::new(crate::Size::new(32, 4), Default::default(), std::sync::Arc::new(|_| {}));
    term.protect_input(b"1234");
    term.feed(b"1234\r\n\x1b]133;A\x071234");
    assert!(term.debug_dump().contains("Screen:\n<secret>\n1234"));
}

#[test]
fn protection_can_retire_after_prompt_or_after_idle_and_pattern_expiry() {
    let mut filter = ProtectedOutput::default();
    filter.begin_echo(b"secret");
    assert!(!filter.retired(Instant::now()));
    filter.filter(b"redrawn\n\x1b]133;A\x07");
    assert!(filter.retired(Instant::now()));
    filter.begin_echo(b"secret");
    filter.filter(b"redrawn\n");
    assert!(filter.retired(Instant::now() + Duration::from_secs(61)));
}

#[test]
fn starting_an_echo_preserves_the_previous_prompt_tail_once() {
    let mut filter = ProtectedOutput::default();
    filter.protect(b"secret");
    assert_eq!(filter.filter(b"user@host s"), b"user@host ");
    filter.begin_echo(b"second");
    assert_eq!(filter.pending(), b"s");
    assert_eq!(filter.filter(b"second"), b"s<secret>");
    assert!(filter.pending().is_empty());
}

#[test]
fn echo_without_newline_retires_on_idle_or_alternate_screen_exit() {
    let now = Instant::now();
    let mut filter = ProtectedOutput::default();
    filter.begin_echo(b"secret");
    assert_eq!(filter.filter_at(b"input",now),b"<secret>");
    assert!(filter.filter_at(b"again",now + Duration::from_secs(8)).is_empty());
    assert!(!filter.retired(now + Duration::from_secs(17)));
    assert!(filter.retired(now + Duration::from_secs(18)));
    assert_eq!(filter.filter_at(b"ready",now + Duration::from_secs(18)),b"ready");
    filter.begin_echo(b"another");
    assert_eq!(filter.filter(b"\x1b[?25l\x1b[?104"),b"<secret>");
    assert_eq!(filter.filter(b"9lready"),b"ready");
    assert!(filter.retired(Instant::now()));
}

#[test]
fn saved_tail_masks_echo_with_and_without_command_marks() {
    for marked in [false, true] {
        let mut t = crate::Terminal::new(crate::Size::new(32, 4), Default::default(), std::sync::Arc::new(|_| {}));
        if marked { t.feed(b"\x1b]133;A\x07\x1b]133;B\x07go\x1b]133;C\x07\r\n"); }
        t.protect_input(b"hidden-value");
        t.feed_session_output(b"hidden-value\r\n");
        if marked { t.feed(b"\x1b]133;D;0\x07"); }
        assert!(t.buffer_text().contains("hidden-value"));
        let saved = t.saved_tail(4).join("\n");
        assert!(!saved.contains("hidden-value"));
        assert!(saved.contains("<secret>"));
    }
}
