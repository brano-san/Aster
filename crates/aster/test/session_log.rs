use super::*;

#[test]
fn plain_lines_strip_fragmented_escape_strings_and_apply_cr_and_backspace() {
    let source = b"starting\rready\x1b[32m!\x08.\x1b[m\r\n\x1b]0;title\x1b\\\xe7\x95\x8c\n\x1bPignored\x1b\\last";
    let mut stream = Stream::new(Mode::PlainText, None);
    let mut out = Vec::new();
    for byte in source { stream.feed(&[*byte], &mut out).unwrap(); }
    stream.finish(&mut out).unwrap();
    assert_eq!(String::from_utf8(out).unwrap(), "ready.\n界\nlast");
}

#[test]
fn name_expansion_is_single_pass_and_cannot_escape_the_log_folder() {
    assert_eq!(file_name_at("{date}_{time}_{profile}_{host}_{pid}.log", "a/{host}", "a:b", 86_461, 42, None).unwrap(),
        "1970-01-02_000101_a_{host}_a_b_42.log");
    for invalid in ["", "../out", r"..\out", "{unknown}", "{pid", "x}", ".."] {
        assert!(file_name(invalid, "", "", 0, 0).is_err());
    }
}

#[test]
fn private_echo_is_excluded_before_plain_and_raw_logs_receive_the_stream() {
    for mode in [Mode::PlainText, Mode::RawBytes] {
        let mut protected = aster_vt::protected_output::ProtectedOutput::default();
        protected.begin_echo(b"private-sample");
        let mut out = Vec::new();
        let mut stream = Stream::new(mode, None);
        for bytes in [b"private-".as_slice(), b"sample\r\n"] {
            stream.feed(&protected.filter(bytes), &mut out).unwrap();
        }
        stream.finish(&mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        assert!(!text.contains("private") && !text.contains("sample"));
        assert!(text.contains("<secret>"));
    }
}

#[test]
fn masked_logs_hold_split_tokens_and_preserve_unmatched_binary_in_raw_mode() {
    let patterns = Arc::new(Patterns::compile(&[]).0);
    for mode in [Mode::PlainText, Mode::RawBytes] {
        let mut out = Vec::new();
        let mut stream = Stream::new(mode, Some(patterns.clone()));
        stream.feed(b"\xff token=exam", &mut out).unwrap();
        stream.feed(b"ple\n", &mut out).unwrap();
        stream.finish(&mut out).unwrap();
        assert!(out.ends_with(b" token=[redacted]\n"));
        if mode == Mode::RawBytes { assert_eq!(out[0], 255); }
    }
}

#[test]
fn overlong_lines_are_truncated_once_and_logging_continues() {
    for mode in [Mode::PlainText, Mode::RawBytes] {
        let mask = (mode == Mode::RawBytes).then(|| Arc::new(Patterns::compile(&[]).0));
        let mut stream = Stream::new(mode, mask);
        let mut out = Vec::new();
        stream.feed(&vec![b'a'; LIMIT + 30], &mut out).unwrap();
        assert!(out.ends_with(b" [line truncated]"));
        stream.feed(b"ignored\nnext\n", &mut out).unwrap();
        stream.finish(&mut out).unwrap();
        assert_eq!(&out[LIMIT..], b" [line truncated]\nnext\n");
    }
}

#[test]
fn plain_updates_overwrite_shorter_lines_and_erase_the_tail() {
    let mut stream = Stream::new(Mode::PlainText, None);
    let mut out = Vec::new();
    for &byte in b"starting\rOK\r\nabc\x08\x08\x1b[K\n123\r\x1b[0Kdone\n" {
        stream.feed(&[byte], &mut out).unwrap();
    }
    assert_eq!(out, b"OK\na\ndone\n");
}

#[test]
fn plain_log_omits_each_alternate_screen_once_even_across_chunks() {
    let mut stream = Stream::new(Mode::PlainText, None);
    let mut out = Vec::new();
    for mode in [47, 1047, 1049] {
        let data = format!("before\x1b[?{mode}hhidden\n\x1b[?{mode}hmore\x1b[?{mode}lafter\n");
        for byte in data.bytes() { stream.feed(&[byte], &mut out).unwrap(); }
    }
    assert_eq!(out, b"before\n[full-screen program output omitted]\nafter\n".repeat(3));
}

#[test]
fn log_file_names_use_the_local_day_across_midnight() {
    let utc = 23 * 3600 + 30 * 60 + 12;
    let local = utc + 5 * 3600 + 30 * 60;
    let clock = [1970, 1, 2, (local / 3600 % 24) as u16, (local / 60 % 60) as u16, (local % 60) as u16];
    assert_eq!(file_name_at("{date}_{time}", "", "", utc, 0, Some(clock)).unwrap(), "1970-01-02_050012");
    assert_eq!(file_name_at("{date}_{time}", "", "", utc, 0, None).unwrap(), "1970-01-01_233012");
}
