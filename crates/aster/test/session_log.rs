use super::*;

#[test]
fn plain_lines_strip_fragmented_escape_strings_and_apply_cr_and_backspace() {
    let source = b"starting\rready\x1b[32m!\x08.\x1b[m\r\n\x1b]0;title\x1b\\\xe7\x95\x8c\n\x1bPignored\x1b\\last";
    let mut stream = Stream::new(Mode::PlainText, None);
    let mut out = Vec::new();
    for byte in source { stream.feed(&[*byte], &mut out).unwrap(); }
    stream.finish(&mut out).unwrap();
    assert_eq!(String::from_utf8(out).unwrap(), "ready.ng\n界\nlast");
}

#[test]
fn name_expansion_is_single_pass_and_cannot_escape_the_log_folder() {
    assert_eq!(file_name("{date}_{time}_{profile}_{host}_{pid}.log", "a/{host}", "a:b", 86_461, 42).unwrap(),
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
