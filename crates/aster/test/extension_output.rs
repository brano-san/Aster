use super::*;
use crate::session::RawOutput;

#[test]
fn subscriptions_skip_old_output_preserve_utf8_and_bound_rate_and_bytes() {
    let raw = RawOutput::default();
    raw.append(b"old");
    let sources = [(9, raw.reader().0)].into_iter().collect();
    let mut stream = Stream::subscribe(&sources);
    let now = Instant::now();
    raw.append(&[0xe2, 0x82]);
    stream.poll(&sources, None, now, |_, _, _| panic!());
    raw.append(&[0xac]);
    stream.poll(&sources, None, now, |pane, text, dropped| { assert_eq!((pane, text, dropped), (9, "€", 0)); true });
    for _ in 1..20 {
        raw.append(b"x");
        stream.poll(&sources, None, now, |_, text, _| { assert_eq!(text, "x"); true });
    }
    raw.append(b"excess");
    stream.poll(&sources, None, now, |_, _, _| panic!());
    raw.append(&vec![b'a'; LIMIT + 4]);
    stream.poll(&sources, None, now + Duration::from_secs(1), |_, text, dropped| { assert_eq!((text.len(), dropped), (LIMIT, 10)); true });
    assert_eq!(stream.sent.len(), 1);
}

#[test]
fn masked_subscription_waits_for_newline_or_deadline_and_keeps_context_after_flush() {
    let raw = RawOutput::default();
    let sources = [(9, raw.reader().0)].into_iter().collect();
    let patterns = Patterns::compile(&[]).0;
    let mut stream = Stream::subscribe(&sources);
    let now = Instant::now();
    let mut messages = Vec::new();
    let mut poll = |ms| stream.poll(&sources, Some(&patterns), now + Duration::from_millis(ms), |pane, text, dropped| {
        messages.push((pane, text.to_owned(), dropped));
        true
    });
    raw.append(b"to");
    poll(0);
    raw.append(b"ken=sample");
    poll(50);
    poll(199);
    poll(200);
    poll(2050);
    raw.append(b"longer\r\n-----BEGIN PRIVATE KEY-----\r\nYWJ");
    poll(2051);
    raw.append(b"jZA==\r\n-----END PRIVATE KEY-----\r\nplain");
    poll(2060);
    poll(4060);
    assert_eq!(messages, [
        (9, "token=[redacted]".into(), 0),
        (9, "\r\n[redacted]\r\n".into(), 0),
        (9, "[redacted]\r\n[redacted]\r\n".into(), 0),
        (9, "plain".into(), 0),
    ]);
}

#[test]
fn masked_stream_handles_styled_tokens_and_bounds_unterminated_lines() {
    let patterns = Patterns::compile(&[]).0;
    let mut line = PendingLine::default();
    let mut lost = 0;
    let now = Instant::now();
    assert_eq!(line.feed(&patterns, "AKIAAAAA\x1b[31mAAAA\x1b[0mAAAAAAAA\n", now, &mut lost), "[redacted]\n");
    assert_eq!(line.feed(&patterns, &"x".repeat(LIMIT), now, &mut lost), "");
    assert_eq!(line.feed(&patterns, "y\nok\n", now, &mut lost), "\nok\n");
    assert_eq!(lost, LIMIT as u64 + 1);
}

#[test]
fn slow_tokens_wait_for_delimiters_or_two_seconds_since_the_last_byte() {
    let patterns = Patterns::compile(&[]).0;
    let mut line = PendingLine::default();
    let mut lost = 0;
    let start = Instant::now();
    let mut feed = |ms, text: &str| line.feed(&patterns, text, start + Duration::from_millis(ms), &mut lost);
    assert_eq!(feed(0, "safe "), "");
    assert_eq!(feed(120, "eyJ"), "");
    assert_eq!(feed(200, ""), "");
    assert_eq!(feed(320, ""), "safe ");
    assert_eq!(feed(700, "abc.def."), "");
    assert_eq!(feed(1000, ""), "");
    assert_eq!(feed(1300, "ghi\nAKIA"), "[redacted]\n");
    assert_eq!(feed(1700, ""), "");
    assert_eq!(feed(1900, "AAAAAAAA"), "");
    assert_eq!(feed(2300, ""), "");
    assert_eq!(feed(2800, "AAAAAAAA!"), "");
    assert_eq!(feed(3000, ""), "[redacted]!");
    assert_eq!(feed(3100, "ok"), "");
    assert_eq!(feed(5099, ""), "");
    assert_eq!(feed(5100, ""), "ok");
    assert_eq!(lost, 0);
}
