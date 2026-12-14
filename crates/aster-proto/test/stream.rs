use super::*;

fn step(expect: &str, send: &str) -> Script {
    Script { expect: expect.to_owned(), send: send.to_owned(), ..Script::default() }
}

#[test]
fn plain_options_pass_bytes_through() {
    let options = StreamOptions::default();
    assert!(options.is_plain());
    let mut outgoing = Outgoing::new(&options);
    let sent = outgoing.feed(b"ls\r\x7f\x1b[A");
    assert_eq!(sent.send, b"ls\r\x7f\x1b[A");
    assert!(sent.echo.is_empty());
    let mut incoming = Incoming::new(&options).0;
    assert!(incoming.start().is_empty());
    assert_eq!(incoming.feed(b"a\nb").display, b"a\nb");
}

#[test]
fn line_mode_echoes_and_sends_whole_lines_with_converted_newlines() {
    let options = StreamOptions { input: InputMode::Readline, newlines_out: Newlines::CrLf, ..StreamOptions::default() };
    assert!(!options.is_plain());
    let mut outgoing = Outgoing::new(&options);
    let typed = outgoing.feed(b"shw\x7fow");
    assert!(typed.send.is_empty());
    assert_eq!(typed.echo, b"\r> show\x1b[K");
    let entered = outgoing.feed(b"\r");
    assert_eq!(entered.send, b"show\r\n");
    assert_eq!(entered.echo, b"\r> show\x1b[K\r\n\r> \x1b[K");
}

#[test]
fn backspace_is_mapped_before_sending() {
    let options = StreamOptions { backspace: Backspace::CtrlH, ..StreamOptions::default() };
    assert_eq!(Outgoing::new(&options).feed(b"a\x7f").send, b"a\x08");
}

#[test]
fn hex_input_sends_parsed_bytes() {
    let options = StreamOptions { input: InputMode::ReadlineHex, ..StreamOptions::default() };
    let mut outgoing = Outgoing::new(&options);
    outgoing.feed(b"de ad");
    assert_eq!(outgoing.feed(b"\r").send, [0xde, 0xad]);
}

#[test]
fn incoming_newlines_and_hex_view() {
    let options = StreamOptions { newlines_in: Newlines::ImplicitCr, ..StreamOptions::default() };
    assert_eq!(Incoming::new(&options).0.feed(b"a\nb").display, b"a\r\nb");
    let options = StreamOptions { hex_output: true, ..StreamOptions::default() };
    let shown = Incoming::new(&options).0.feed(b"AB").display;
    assert!(String::from_utf8(shown).unwrap().starts_with("00000000  41 42"));
}

#[test]
fn login_script_replies_to_raw_output_and_then_stops() {
    let options = StreamOptions {
        hex_output: true,
        login: vec![step("", r"\r"), step("login:", r"admin\r"), step("Password:", r"secret\r")],
        ..StreamOptions::default()
    };
    let mut incoming = Incoming::new(&options).0;
    assert_eq!(incoming.start(), b"\r");
    assert_eq!(incoming.feed(b"\x1b[1mlog").reply, b"");
    assert_eq!(incoming.feed(b"in:").reply, b"admin\r");
    assert_eq!(incoming.feed(b"Password:").reply, b"secret\r");
    assert!(incoming.feed(b"Password:").reply.is_empty());
}

#[test]
fn a_bad_login_pattern_is_reported() {
    let options = StreamOptions { login: vec![Script { expect: "(".to_owned(), regex: true, ..Script::default() }], ..StreamOptions::default() };
    let (mut incoming, error) = Incoming::new(&options);
    assert!(error.is_some_and(|e| e.starts_with("Script 0")));
    assert_eq!(incoming.feed(b"(").display, b"(");
    assert!(incoming.start().is_empty());
}

#[test]
fn timestamps_mark_first_bytes_and_empty_lines_without_splitting_crlf() {
    let mut incoming = Incoming::new(&StreamOptions { timestamps: true, ..Default::default() }).0;
    let a = "\x1b[2m[01:02:03.004] \x1b[22m";
    let b = "\x1b[2m[11:22:33.444] \x1b[22m";
    assert!(incoming.feed_timed(&[], || panic!()).display.is_empty());
    assert_eq!(incoming.feed_timed(b"a", || [1,2,3,4]).display, format!("{a}a").as_bytes());
    assert_eq!(incoming.feed_timed(b"bc\r", || panic!()).display, b"bc\r");
    assert_eq!(incoming.feed_timed(b"\n\nb\rc\n", || [11,22,33,444]).display, format!("\n{b}\n{b}b\r{b}c\n").as_bytes());
}

#[test]
fn conversion_precedes_timestamps_and_hex_rows_each_get_one_prefix() {
    let options = StreamOptions { timestamps: true, newlines_in: Newlines::Strip, ..Default::default() };
    let mut incoming = Incoming::new(&options).0;
    let prefix = "\x1b[2m[23:59:58.999] \x1b[22m";
    let clock = || [23,59,58,999];
    assert_eq!(incoming.feed_timed(b"a\r\nb", clock).display, format!("{prefix}ab").as_bytes());
    let mut hex = Incoming::new(&StreamOptions { hex_output: true, ..options }).0;
    let text = String::from_utf8(hex.feed_timed(&[0x41; 19], clock).display).unwrap();
    assert!(text.starts_with(&format!("{prefix}00000000")));
    assert!(text.contains(&format!("\r\n{prefix}00000010")));
    assert_eq!(text.matches(prefix).count(), 2);
}

#[test]
fn protected_text_keeps_only_the_device_newline_conversion() {
    for input in [InputMode::Readline, InputMode::ReadlineHex, InputMode::LocalEcho] {
        let options = StreamOptions { input, newlines_out: Newlines::CrLf, ..Default::default() };
        let mut outgoing = Outgoing::new(&options);
        assert_eq!(outgoing.protected_input(b"private-text\r"), b"private-text\r\n");
        assert!(!String::from_utf8_lossy(&outgoing.feed(b"\x1b[A").echo).contains("private"));
    }
}

#[test]
fn direct_input_preserves_echo_and_cr_state_across_packets() {
    use crate::input::{map_backspace, InputProcessor};
    use crate::newline::NewlineConverter;
    for mode in [InputMode::Normal, InputMode::LocalEcho] {
        for backspace in [Backspace::Backspace, Backspace::CtrlH, Backspace::CtrlQuestion, Backspace::Delete] {
            for newlines_out in [Newlines::Keep, Newlines::CrLf, Newlines::ImplicitLf] {
                let mut stream = Outgoing::new(&StreamOptions { input: mode, backspace, newlines_out, ..Default::default() });
                let mut expected = InputProcessor::new(mode);
                let mut convert = NewlineConverter::new(newlines_out);
                for part in [b"\xe7".as_slice(), b"\x95\x8c\x1b[", b"Dq\x7f\r", b"", b"\n", b"\rx"] {
                    let mut reference = expected.feed(&map_backspace(part, backspace));
                    reference.send = convert.convert(&reference.send);
                    assert_eq!(stream.feed(part), reference);
                }
            }
        }
    }
}

#[test]
fn hex_stream_validates_tokens_and_restores_prompt_history_and_cancel() {
    let options = StreamOptions { input: InputMode::ReadlineHex, ..StreamOptions::default() };
    let mut outgoing = Outgoing::new(&options);
    let prompt = b"\rhex> \x1b[K";
    assert_eq!(outgoing.feed(b"\r").echo, b"\rhex> \x1b[K\r\n\rhex> \x1b[K");
    for text in ["aa f\r", "gg\r", "0x\r", "éé\r"] {
        let typed = outgoing.feed(text.as_bytes());
        assert!(typed.send.is_empty());
        assert!(typed.echo.ends_with(b"\r\n[invalid hex]\r\n\rhex> \x1b[K"));
        assert_eq!(outgoing.feed(b"ff\r").send, [255]);
    }
    assert_eq!(outgoing.feed(b"0x0a 1B ff 0X0203\r").send, [10, 27, 255, 2, 3]);
    let interrupt = outgoing.feed(b"a\x03");
    assert_eq!(interrupt.send, [3]);
    assert!(interrupt.echo.ends_with(prompt));
    assert_eq!(outgoing.feed(b"\x1b[A\r").send, [10, 27, 255, 2, 3]);
}
