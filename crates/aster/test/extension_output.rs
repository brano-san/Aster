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

thread_local! {
    pub static LOCKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[test]
fn silent_subscriptions_do_not_lock_rings() {
    let outputs = (0..64).map(|_| RawOutput::default()).collect::<Vec<_>>();
    let sources: Sources = outputs.iter().enumerate().map(|(i, o)| (i as u64, o.reader().0)).collect();
    let mut streams: Vec<_> = (0..4).map(|_| Stream::subscribe(&sources)).collect();
    let start = Instant::now();
    let mut work = Schedule::new();
    work.enable(&sources, true);
    work.events.try_recv().unwrap();
    work.notified(start);
    work.prepare(&sources, start + BATCH);
    for stream in &mut streams {
        stream.dispatch(&sources, &mut work, None, start + BATCH, |_, _, _| panic!());
    }
    LOCKS.set(0);
    for step in 1..=2400 {
        let now = start + Duration::from_millis(step * 50);
        assert!(work.events.is_empty());
        assert_eq!(work.next(), None);
        work.prepare(&sources, now);
        for stream in &mut streams {
            stream.dispatch(&sources, &mut work, None, now, |_, _, _| panic!());
        }
    }
    eprintln!("idle panes=64 streams=4 seconds=120 locks={}", LOCKS.get());
    assert_eq!(LOCKS.get(), 0);
    for _ in 0..1024 { outputs[9].append(&[b'x'; 1024]); }
    let now = start + Duration::from_secs(121);
    work.events.try_recv().unwrap();
    assert!(work.events.is_empty());
    work.notified(now);
    assert_eq!(work.next(), Some(now + BATCH));
    work.prepare(&sources, now + BATCH);
    for stream in &mut streams {
        stream.dispatch(&sources, &mut work, None, now + BATCH, |pane, text, dropped| {
            assert_eq!(pane, 9);
            assert_eq!(text.len(), LIMIT);
            assert_eq!(dropped, (1024 * 1024 - LIMIT) as u64);
            true
        });
        assert_eq!(stream.sent.len(), 1);
    }
    assert_eq!(LOCKS.get(), streams.len());
    outputs[9].append(b"one");
    assert_eq!(work.events.len(), 1);
    work.enable(&sources, false);
    work.events.try_recv().unwrap();
    outputs[9].append(b"two");
    assert!(work.events.is_empty());
}

#[test]
fn coalesced_stream_retries_in_round_robin_and_observes_mask_deadlines() {
    let a = RawOutput::default();
    let b = RawOutput::default();
    let sources = [(1, a.reader().0), (2, b.reader().0)].into_iter().collect();
    let mut stream = Stream::subscribe(&sources);
    let mut work = Schedule::new();
    let start = Instant::now();
    work.enable(&sources, true);
    a.append(b"one\n");
    b.append(b"two\n");
    work.events.try_recv().unwrap();
    work.notified(start);
    let patterns = Patterns::compile(&[]).0;
    let mut run = |ms: u64, ok: bool| {
        let now = start + Duration::from_millis(ms);
        if work.events.try_recv().is_ok() { work.notified(now - BATCH); }
        work.prepare(&sources, now);
        let mut output = Vec::new();
        stream.dispatch(&sources, &mut work, Some(&patterns), now, |pane, text, dropped| {
            output.push((pane, text.to_string(), dropped));
            ok
        });
        (output, work.next().map(|at| at.duration_since(start).as_millis()))
    };
    assert_eq!(run(50, false), (vec![(1, "one\n".into(), 0)], Some(100)));
    assert_eq!(run(100, true), (vec![(2, "two\n".into(), 0)], Some(150)));
    assert_eq!(run(150, true), (vec![(1, "".into(), 4)], None));
    b.append(b"first tail");
    assert_eq!(run(200, true), (vec![], Some(400)));
    assert_eq!(run(400, true), (vec![(2, "first ".into(), 0)], Some(2200)));
    assert_eq!(run(2200, true), (vec![(2, "tail".into(), 0)], None));
}

#[test]
fn one_notification_covers_interleaved_updates_to_all_panes() {
    let outputs = (0..64).map(|_| RawOutput::default()).collect::<Vec<_>>();
    let sources: Sources = outputs.iter().enumerate().map(|(i, o)| (i as u64, o.reader().0)).collect();
    let mut work = Schedule::new();
    let now = Instant::now();
    work.enable(&sources, true);
    work.events.try_recv().unwrap();
    work.notified(now);
    work.prepare(&sources, now + BATCH);
    let mut wakes = 0;
    for output in &outputs {
        output.append(b"x");
        if work.events.try_recv().is_ok() {
            work.notified(now + BATCH);
            wakes += 1;
        }
    }
    work.prepare(&sources, now + BATCH * 2);
    eprintln!("changed={} notifications={wakes}", work.ready.len());
    assert_eq!(work.ready.len(), 64);
    assert_eq!(wakes, 1);
    outputs[3].append(b"y");
    work.events.try_recv().unwrap();
    work.notified(now + BATCH * 2);
    work.prepare(&sources, now + BATCH * 3);
    assert_eq!(work.ready, BTreeSet::from([3]));
    work.enable(&sources, false);
    work.enable(&sources, true);
    assert_eq!(work.events.len(), 1);
}

#[test]
fn changing_privacy_keeps_pem_and_suppresses_the_unfinished_line() {
    let raw = RawOutput::default();
    let sources = [(9, raw.reader().0)].into_iter().collect();
    let mut stream = Stream::subscribe(&sources);
    let mut output = String::new();
    let mut send = |_, text: &str, _| { output.push_str(text); true };
    raw.append(b"-----BEGIN PRIVATE KEY-----\n");
    stream.poll(&sources, Some(&Patterns::compile(&[]).0), Instant::now(), &mut send);
    stream.privacy_changed();
    raw.append(b"YWJjZA==\npartial");
    let changed = Patterns::compile(&["other".into()]).0;
    stream.poll(&sources, Some(&changed), Instant::now(), &mut send);
    stream.privacy_changed();
    raw.append(b"-tail\n-----END PRIVATE KEY-----\nplain\n");
    stream.poll(&sources, Some(&changed), Instant::now(), &mut send);
    assert_eq!(output, "[redacted]\n[redacted]\n\n[redacted]\nplain\n");
}

#[test]
fn changing_privacy_inside_a_styled_header_protects_the_next_line() {
    let raw = RawOutput::default();
    let sources = [(9, raw.reader().0)].into_iter().collect();
    let mut stream = Stream::subscribe(&sources);
    let mut output = String::new();
    let mut send = |_, text: &str, _| { output.push_str(text); true };
    raw.append(b"\x1b[31m-----BE");
    stream.poll(&sources, Some(&Patterns::compile(&[]).0), Instant::now(), &mut send);
    stream.privacy_changed();
    raw.append(b"GIN PRIVATE KEY-----\x1b[0m\nYWJjZA==\n-----END PRIVATE KEY-----\nplain\n");
    stream.poll(&sources, Some(&Patterns::compile(&["other".into()]).0), Instant::now(), &mut send);
    assert_eq!(output, "\n[redacted]\n[redacted]\nplain\n");
}

#[test]
fn ready_burst_visits_each_ring_once() {
    let outputs = (0..20).map(|_| RawOutput::default()).collect::<Vec<_>>();
    let sources = outputs.iter().enumerate().map(|(i, o)| (i as u64 + 1, o.reader().0)).collect();
    let mut stream = Stream::subscribe(&sources);
    let mut work = Schedule::new();
    let now = Instant::now();
    work.enable(&sources, true);
    work.events.try_recv().unwrap();
    work.notified(now);
    work.prepare(&sources, now + BATCH);
    stream.dispatch(&sources, &mut work, None, now + BATCH, |_, _, _| panic!());
    for output in &outputs { output.append(&[b'x'; 32]); }
    work.events.try_recv().unwrap();
    work.notified(now + BATCH);
    let mut sent = Vec::new();
    LOCKS.set(0);
    for step in 2..=21 {
        let at = now + BATCH * step;
        work.prepare(&sources, at);
        stream.dispatch(&sources, &mut work, None, at, |pane, text, dropped| {
            assert_eq!((text.len(), dropped), (32, 0));
            sent.push(pane);
            true
        });
    }
    assert_eq!(sent, (1..=20).collect::<Vec<_>>());
    assert_eq!(work.next(), None);
    eprintln!("ready_panes=20 ring_locks={}", LOCKS.get());
    assert_eq!(LOCKS.get(), 20);
}

thread_local! {
    pub static VISITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub static DUE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[test]
fn ready_burst_has_one_continuation_for_both_subscribers() {
    let outputs = (0..20).map(|_| RawOutput::default()).collect::<Vec<_>>();
    let sources = outputs.iter().enumerate().map(|(i, o)| (i as u64 + 1, o.reader().0)).collect();
    let mut streams = [Stream::subscribe(&sources), Stream::subscribe(&sources)];
    let mut work = Schedule::new();
    let start = Instant::now();
    work.enable(&sources, true);
    for output in &outputs { output.append(&[b'x'; 32]); }
    work.events.try_recv().unwrap();
    work.notified(start);
    VISITS.set(0);
    DUE.set(0);
    let mut sent = [0;2];
    for step in 1..=20 {
        let now = start+BATCH*step;
        work.prepare(&sources, now);
        for (n,stream) in streams.iter_mut().enumerate() {
            stream.dispatch(&sources, &mut work, None, now, |pane, text, dropped| {
                assert_eq!((pane, text.len(), dropped), (u64::from(step),32,0));
                sent[n] += 1;
                true
            });
        }
    }
    assert_eq!(sent,[20,20]);
    eprintln!("MEASURE subscribers=2 ready_visits={} reschedules={}", VISITS.get(), DUE.get());
    assert_eq!((VISITS.get(), DUE.get()), (40,0));
    assert_eq!(work.next(), None);
}

#[test]
fn subscription_visits_masked_ranges_without_a_range_vector() {
    let mask = Patterns::compile(&[]).0;
    let mut pending = PendingLine::default();
    let input = "token=example ".repeat(128);
    let mut out = String::new();
    let mut emit = || {
        out.clear();
        pending.text.push_str(&input);
        pending.flush(&mask, &mut out, true, Instant::now());
    };
    emit();
    let (calls, growth, bytes) = crate::session_writer::allocations(emit);
    assert_eq!(out, "token=[redacted] ".repeat(128));
    eprintln!("WIRE extension mask calls={calls} growth={growth} bytes={bytes}");
    assert_eq!(growth, 0);
}

#[test]
fn a_subscription_begun_inside_a_key_hides_the_rest_of_it() {
    let patterns = Patterns::compile(&[]).0;
    let key = |i: usize| format!("\x1b[1m{i:03}MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcw\x1b[0m\r\n");
    let body: String = (0..20).map(key).collect();
    let long: String = (0..3000).map(key).collect();
    for (before, after, hidden) in [
        (format!("$ cat key\r\n-----BEGIN PRIVATE KEY-----\r\n{body}"), body.clone(), true),
        ("$ cat key\r\n-----BEGIN PRIV".into(), format!("ATE KEY-----\r\n{body}"), true),
        (body.clone(), body.clone(), true),
        (body[..body.len() - 20].into(), body[body.len() - 20..].into(), true),
        (long, body.clone(), false),
        (format!("$ cat cert\r\n-----BEGIN CERTIFICATE-----\r\n{body}"), body.clone(), false),
        ("$ ".into(), "ls\r\nREADME\r\n".into(), false),
        ("x".repeat(2 * LIMIT), "yy\r\n".into(), false),
    ] {
        let raw = RawOutput::default();
        let sources = [(9, raw.reader().0)].into_iter().collect();
        raw.append(before.as_bytes());
        let mut stream = Stream::subscribe(&sources);
        raw.append(after.as_bytes());
        raw.append(b"plain text\r\n");
        let mut seen = String::new();
        stream.poll(&sources, Some(&patterns), Instant::now(), |_, text, _| { seen.push_str(text); true });
        assert!(seen.ends_with("plain text\r\n"), "{seen}");
        if hidden { assert!(!seen.contains("MIIE") && !seen.contains("ASCBKcw") && seen.contains("[redacted]"), "{before:.60?}: {seen}"); }
        else { assert_eq!(seen, format!("{after}plain text\r\n"), "{before:.60?}"); }
    }
}

#[test]
fn switching_the_mask_keeps_the_state_of_a_key_in_a_subscription() {
    let patterns = Patterns::compile(&[]).0;
    let begin = "-----BEGIN PRIVATE KEY-----\n";
    let key = "MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcw\n";
    let end = "-----END PRIVATE KEY-----\n";
    let sent = |steps: &[(bool, String)]| {
        let raw = RawOutput::default();
        let sources = [(9, raw.reader().0)].into_iter().collect();
        let mut stream = Stream::subscribe(&sources);
        let mut seen = String::new();
        let mut last = None;
        for (masked, text) in steps {
            if last.replace(*masked).is_some_and(|last| last != *masked) { stream.privacy_changed(); }
            raw.append(text.as_bytes());
            stream.poll(&sources, Some(&patterns).filter(|_| *masked), Instant::now(), |_, text, _| { seen.push_str(text); true });
        }
        seen
    };
    let names = "README\nsrc\n";
    assert_eq!(sent(&[(true, format!("{begin}{key}")), (false, end.into()), (true, names.into())]), format!("[redacted]\n[redacted]\n{end}{names}"));
    assert_eq!(sent(&[(true, names.into()), (false, format!("{begin}{key}")), (true, format!("{key}{end}{names}"))]), format!("{names}{begin}{key}[redacted]\n[redacted]\n{names}"));
    assert_eq!(sent(&[(false, format!("{begin}{key}")), (true, format!("{key}{end}{names}"))]), format!("{begin}{key}[redacted]\n[redacted]\n{names}"));
}
