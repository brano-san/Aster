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
fn an_idle_prompt_prefix_is_masked_in_a_snapshot() {
    let mut term = crate::Terminal::new(crate::Size::new(32, 4), Default::default(), std::sync::Arc::new(|_| {}));
    term.enable_fixture_recording();
    term.protected_output.get_or_insert_with(Default::default).protect(b"secret");
    term.feed_session_output(b"user@host s");
    let snapshot = term.capture_fixture().unwrap().verify_and_replay(crate::fixture::Chunking::Captured).unwrap();
    assert!(snapshot.buffer_text().contains("user@host <secret>"));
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
    assert_eq!(filter.filter_at(b"expired", Instant::now()+Duration::from_secs(61)).as_ref(), b"expired");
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
fn starting_an_echo_masks_the_previous_prompt_tail_once() {
    let mut filter = ProtectedOutput::default();
    filter.protect(b"secret");
    assert_eq!(filter.filter(b"user@host s"), b"user@host ");
    filter.begin_echo(b"second");
    assert!(filter.pending().is_empty());
    assert_eq!(filter.final_tail(),b"<secret>");
    assert_eq!(filter.filter(b"second"), b"<secret><secret>");
    assert!(filter.pending().is_empty());
}

#[test]
fn echo_without_newline_retires_on_idle_or_alternate_screen_exit() {
    let now = Instant::now();
    let mut filter = ProtectedOutput::default();
    filter.begin_echo(b"secret");
    assert_eq!(filter.filter_at(b"input",now).as_ref(),b"<secret>");
    assert!(filter.filter_at(b"again",now + Duration::from_secs(8)).is_empty());
    assert!(!filter.retired(now + Duration::from_secs(17)));
    assert!(filter.retired(now + Duration::from_secs(18)));
    assert_eq!(filter.filter_at(b"ready",now + Duration::from_secs(18)).as_ref(),b"ready");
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

#[test]
fn idle_output_borrows_each_chunk_only_after_private_echo_ends() {
    let echo = b"private-input\r\n\x1b]133;A\x07";
    for cut in 0..=echo.len() {
        let mut t = crate::Terminal::new(crate::Size::new(32, 2), Default::default(), std::sync::Arc::new(|_| {}));
        t.archive_limit(1);
        t.protect_input(b"private-input");
        let (first,last) = echo.split_at(cut);
        let mut received = t.feed_session_output(first).into_owned();
        received.extend_from_slice(&t.feed_session_output(last));
        assert_eq!(received, b"<secret>");
        let clean = t.feed_session_output(b"visible");
        assert!(matches!(clean, std::borrow::Cow::Borrowed(b"visible")));
        assert!(t.debug_dump().contains("<secret>\nvisible"));
        t.protect_input(b"second");
        assert_eq!(t.feed_session_output(b"second").as_ref(), b"<secret>");
    }
}

#[test]
fn expired_pending_and_committed_prefixes_are_flushed_before_borrowing() {
    for repeat in [false,true] {
        let mut filter = ProtectedOutput::default();
        filter.protect(b"abcdef");
        assert!(filter.filter(b"abc").is_empty());
        if repeat { filter.begin_echo(b"again"); }
        let later = Instant::now() + Duration::from_secs(61);
        assert_eq!(filter.filter_at(b"tail",later).as_ref(),b"<secret>tail");
        assert!(matches!(filter.filter_at(b"next",later),Cow::Borrowed(b"next")));
        assert_eq!(filter.withheld,0);
    }
}

#[test]
fn split_protected_tail_never_leaves_filter() {
    for suffix in *b"hx!" {
        let mut f = ProtectedOutput::default();
        f.begin_echo(b"abcdefgh");
        assert_eq!(f.filter(b"\n"),b"<secret>");
        let now = Instant::now()+Duration::from_millis(2100);
        assert!(f.filter_at(b"abcdefg",now).is_empty());
        assert!(f.pending().is_empty());
        assert!(f.pending().is_empty());
        if suffix == b'!' { f.begin_echo(b"new-value"); }
        let bytes = f.filter_at(&[suffix],now+Duration::from_millis(201)).into_owned();
        assert_eq!(bytes,match suffix {
            b'h' => b"<secret>".as_slice(),
            b'x' => b"abcdefgx",
            _ => b"<secret><secret>",
        });
        assert!(f.pending().is_empty());
    }
}

#[test]
fn title_tables_retire_after_prompt() {
    for end in [b"\n\x1b]133;A\x07".as_slice(),b"\x1b[?1049l"] {
        let mut f = ProtectedOutput::default();
        let value = "x".repeat(65536);
        f.begin_echo(format!("{value}\nabc").as_bytes());
        let frozen = f.frozen_mask().unwrap();
        let table = Arc::downgrade(&f.patterns[0].table);
        assert_eq!(table.strong_count(),3);
        f.filter(end);
        assert_eq!(f.clean_title("abc"),"<secret>");
        f.filter(b"next");
        assert!(f.title_patterns.is_empty());
        assert_eq!(table.strong_count(),1);
        assert_eq!(frozen.clean_frozen(&value),"<secret>");
        drop(frozen);
        assert!(table.upgrade().is_none());
    }
}

#[test]
fn pending_grid_tracks_decisions_across_wrap_and_scroll() {
    for alt in [false,true] {
        for suffix in [b"h".as_slice(),b"x"] {
            let mut term = crate::Terminal::new(crate::Size::new(4,3),Default::default(),Arc::new(|_| {}));
            if alt { term.feed(b"\x1b[?1049h"); }
            term.protect_input(b"abcdefgh");
            term.feed(b"\n");
            term.protected_output.as_mut().unwrap().window.as_mut().unwrap().last -= Duration::from_secs(3);
            term.feed(b"abcdefg");
            assert!(term.buffer_text().contains("abcdefg"));
            assert!(!term.saved_tail(10).join("").contains("abcdefg"));
            term.feed(suffix);
            assert_eq!(term.saved_tail(10).join("").contains("abcdefg"),suffix==b"x");
            if alt {
                term.sample_rewind(Instant::now()+Duration::from_secs(2));
                assert_eq!(term.rewind_frame(None,0).is_some_and(|(_,t)| t.buffer_text().contains("abcdefgx")),suffix==b"x");
            }
        }
    }
}

#[test]
fn private_title_survives_idle_until_terminator() {
    for end in [7,24] {
        let events = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = events.clone();
        let mut term = crate::Terminal::new(crate::Size::new(8,3),Default::default(),Arc::new(move |e| sink.lock().unwrap().push(e)));
        term.protect_input(b"abc");
        term.feed(b"\n\x1b]2;abc");
        term.protected_output.as_mut().unwrap().window.as_mut().unwrap().last -= Duration::from_secs(3);
        term.feed(&[end]);
        if end == 7 { assert!(events.lock().unwrap().contains(&crate::VtEvent::Title("<secret>".into()))); }
        assert!(term.protected_output.as_ref().unwrap().title_patterns.is_empty());
    }
}

#[test]
fn expired_tail_is_published_once_across_attach() {
    let mut f = ProtectedOutput::default();
    f.protect(b"abcdefgh");
    assert!(f.filter(b"abcdefg").is_empty());
    for p in &mut f.patterns { p.expires -= Duration::from_secs(61); }
    assert!(f.retired(Instant::now()));
    assert_eq!(f.final_tail(),b"<secret>");
    let mut replay = f.take_retired_tail(Instant::now());
    assert_eq!(replay,b"<secret>");
    assert!(f.take_retired_tail(Instant::now()).is_empty());
    assert!(f.pending().is_empty());
    replay.extend(f.filter(b"tail"));
    assert_eq!(replay,b"<secret>tail");
    assert!(f.final_tail().is_empty());
}

#[test]
fn unfinished_private_title_survives_another_registration() {
    let events = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = events.clone();
    let mut term = crate::Terminal::new(crate::Size::new(8,3),Default::default(),Arc::new(move |e| sink.lock().unwrap().push(e)));
    term.protect_input(b"abc");
    term.feed(b"\n\x1b]2;ab");
    term.protected_output.as_mut().unwrap().window.as_mut().unwrap().last -= Duration::from_secs(3);
    term.feed(b"c");
    for p in &mut term.protected_output.as_mut().unwrap().title_patterns { p.expires -= Duration::from_secs(61); }
    term.protect_input(b"xyz");
    term.feed(b"\x07");
    assert!(events.lock().unwrap().contains(&crate::VtEvent::Title("<secret>".into())));
}
