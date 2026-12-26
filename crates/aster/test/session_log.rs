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

fn raw_job() -> Job {
    Job { settings: Settings { mode: Mode::RawBytes, folder: "logs".into(), file_name: "test.log".into() },
        profile: String::new(), host: String::new(), patterns: None, pem: PemState::default(), begun: String::new() }
}

#[test]
fn full_log_drains_accepted_bytes_before_reporting_stop_or_overflow() {
    for overflow in [false, true] {
        let dir = crate::test_dir::TestDir::new("log");
        let (events, rx) = bounded(4);
        let (release, gate) = bounded(1);
        let wait = Duration::from_secs(5);
        let log = Log::new(Some(dir.clone()), Arc::new(move |_, active, error| {
            events.send((active, error)).unwrap();
            if active { gate.recv_timeout(wait).unwrap(); }
        }));
        log.set(Some(raw_job()), 0);
        assert_eq!(rx.recv_timeout(wait).unwrap(), (true, None));
        let bytes: Vec<_> = (0..512).map(|i| i as u8).collect();
        for byte in &bytes { log.record(&[*byte]); }
        if overflow { log.record(b"extra"); }
        log.set(None, 0);
        assert!(rx.try_recv().is_err());
        release.send(()).unwrap();
        let (active, error) = rx.recv_timeout(wait).unwrap();
        assert!(!active);
        assert_eq!(error.is_some(), overflow);
        assert_eq!(std::fs::read(dir.join("logs/test.log")).unwrap(), bytes);
    }
}

#[test]
fn log_start_after_reader_eof_does_not_leave_worker() {
    let log = Log::new(None, Arc::new(|_, _, _| {}));
    log.finish();
    log.set(Some(raw_job()), 0);
    assert!(log.state.lock().unwrap().writer.is_none());
}

thread_local! {
    static BUFFER_BYTES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub fn track(bytes: usize) {
    BUFFER_BYTES.with(|n| n.set(n.get() + bytes));
}

#[test]
fn unchanged_lines_do_not_build_a_cell_or_byte_map() {
    let mask = Arc::new(Patterns::compile(&[]).0);
    for mode in [Mode::PlainText, Mode::RawBytes] {
        for size in [80, 512 * 1024] {
            let input = vec![b'x'; size];
            let mut stream = Stream::new(mode, Some(mask.clone()));
            let mut output = Vec::new();
            BUFFER_BYTES.set(0);
            stream.feed(&input, &mut output).unwrap();
            stream.finish(&mut output).unwrap();
            assert_eq!(output, input);
            eprintln!("log plain={} size={size} temp_bytes={}", mode == Mode::PlainText, BUFFER_BYTES.get());
            assert_eq!(BUFFER_BYTES.get(), 0);
        }
    }
}

#[test]
fn shutdown_closes_admission_before_draining_the_log() {
    let log = Log::new(None, Arc::new(|_, _, _| {}));
    let (tx, rx) = bounded(4);
    let worker = Arc::downgrade(&log.state);
    log.state.lock().unwrap().writer = Some(Writer { tx, overflow: Arc::default() });
    log.record(b"one");
    log.record(b"two");
    stop_recording(&worker);
    log.record(b"late");
    let state = log.state.lock().unwrap();
    assert!(state.closed && state.writer.is_none());
    drop(state);
    assert!(matches!(rx.try_recv(), Ok(Message::Data(bytes)) if bytes == b"one"));
    assert!(matches!(rx.try_recv(), Ok(Message::Data(bytes)) if bytes == b"two"));
    assert!(matches!(rx.try_recv(), Err(crossbeam_channel::TryRecvError::Disconnected)));
}

impl Log {
    pub(crate) fn pause_writer(&self) -> impl FnOnce() -> (usize, Vec<u8>, bool) {
        let (tx, rx) = bounded(512);
        let overflow = Arc::new(AtomicBool::new(false));
        self.state.lock().unwrap().writer = Some(Writer { tx, overflow: overflow.clone() });
        move || {
            let count = rx.len();
            let bytes = rx.try_iter().flat_map(|message| match message {
                Message::Data(data) => data,
                Message::Mask(_) => unreachable!(),
            }).collect();
            (count, bytes, overflow.load(Ordering::Acquire))
        }
    }
}

#[test]
fn blocked_log_restart_bounds_workers_and_drains_accepted_bytes() {
    let dir = crate::test_dir::TestDir::new("restart");
    let (events, rx) = crossbeam_channel::unbounded();
    let (release, gate) = bounded::<()>(1);
    let wait = Duration::from_secs(30);
    let log = Log::new(Some(dir.clone()), Arc::new(move |_, active, error| {
        events.send((active, error)).unwrap();
        if active { let _ = gate.recv_timeout(wait); }
    }));
    let mut admitted = 0;
    for _ in 0..16 {
        log.set(Some(raw_job()), 0);
        let (active, error) = rx.recv_timeout(wait).unwrap();
        if active {
            admitted += 1;
            for _ in 0..512 { log.record(&[1; 8192]); }
        } else {
            assert!(error.is_some());
        }
        log.set(None, 0);
    }
    let workers = WORKERS.lock().unwrap().as_ref().unwrap().iter().filter(|(state, _)| state.ptr_eq(&Arc::downgrade(&log.state))).count();
    let queued_bytes = admitted * 512 * 8192 * size_of::<u8>();
    eprintln!("log_attempts=16 active_workers={workers} queued_bytes={queued_bytes}");
    drop(release);
    for _ in 0..admitted { assert_eq!(rx.recv_timeout(wait).unwrap(), (false, None)); }
    assert_eq!(std::fs::read(dir.join("logs/test.log")).unwrap(), vec![1; 512 * 8192]);
    log.set(Some(raw_job()), 0);
    assert_eq!(rx.recv_timeout(wait).unwrap(), (true, None));
    log.record(b"second");
    log.finish();
    assert_eq!(rx.recv_timeout(wait).unwrap(), (false, None));
    assert_eq!(std::fs::read(dir.join(format!("logs/test ({admitted}).log"))).unwrap(), b"second");
    assert_eq!(workers, 1);
    assert_eq!(admitted, 1);
}

#[test]
fn idle_log_disarms_after_flush() {
    use std::cell::Cell;
    #[derive(Default)]
    struct Sink(usize, usize);
    impl Write for Sink {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> { self.0 += data.len(); Ok(data.len()) }
        fn flush(&mut self) -> io::Result<()> { self.1 += 1; Ok(()) }
    }
    for count in [0,1,10] {
        let mut sink = Sink::default();
        let start = Instant::now();
        let clock = Cell::new(start);
        let mut waits = Vec::new();
        write_messages(Stream::new(Mode::RawBytes,None), BufWriter::new(&mut sink), || clock.get(), |deadline| {
            let n = waits.len();
            waits.push(deadline);
            if n < count {
                clock.set(start + Duration::from_millis(n as u64 * 100));
                Ok(Message::Data(vec![1]))
            } else if let Some(at) = deadline {
                assert_eq!(at, start + Duration::from_secs(1));
                clock.set(at);
                Err(RecvTimeoutError::Timeout)
            } else {
                clock.set(start + Duration::from_secs(60));
                Err(RecvTimeoutError::Disconnected)
            }
        }).unwrap();
        let timed = waits.iter().flatten().count();
        eprintln!("MEASURE records={count} timed={timed} untimed={} flushes={}", waits.len()-timed, sink.1);
        assert_eq!((timed, waits.len()-timed, sink.0, sink.1), (count, if count == 0 { 1 } else { 2 }, count, 1+usize::from(count>0)));
    }
}

#[test]
fn private_exports_use_platform_creation() {
    let dir = crate::test_dir::TestDir::new("sharing");
    let path = dir.join("session.log");
    let mut log = create(&dir, "session.log").unwrap();
    log.write_all(b"active").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"active");
    #[cfg(windows)]
    let exclusive = std::fs::OpenOptions::new().write(true).open(&path).is_err();
    #[cfg(unix)]
    let exclusive = {
        use std::os::unix::fs::PermissionsExt;
        path.metadata().unwrap().permissions().mode() & 0o077 == 0
    };
    drop(log);
    drop(create(&dir, "session.log").unwrap());
    assert_eq!(std::fs::read(&path).unwrap(), b"active");
    assert!(exclusive);
}

#[test]
fn blocked_log_reconnect_limits_writers_across_generations() {
    let dir = crate::test_dir::TestDir::new("reconnect");
    let (events, rx) = crossbeam_channel::unbounded();
    let (release, gate) = crossbeam_channel::unbounded::<()>();
    let wait = Duration::from_secs(10);
    let status: Status = Arc::new(move |_, active, error| {
        events.send((active, error)).unwrap();
        if active { let _ = gate.recv_timeout(wait); }
    });
    let connect = || Log::for_pane(u64::MAX, Some(dir.clone()), status.clone());
    let mut admitted = 0;
    for _ in 0..16 {
        let log = connect();
        log.set(Some(raw_job()), 0);
        let (active, error) = rx.recv_timeout(wait).unwrap();
        if active {
            admitted += 1;
            for _ in 0..512 { log.record(&[7;8192]); }
        } else { assert!(error.is_some()); }
        log.finish();
    }
    drop(release);
    for _ in 0..admitted { assert_eq!(rx.recv_timeout(wait).unwrap(), (false,None)); }
    eprintln!("MEASURE generations=16 workers={admitted} bytes={}", admitted * 512 * 8192 * size_of::<u8>());
    assert_eq!(admitted, 1);
    assert_eq!(std::fs::read(dir.join("logs/test.log")).unwrap(), vec![7;512 * 8192]);
    let log = connect();
    log.set(Some(raw_job()), 0);
    assert_eq!(rx.recv_timeout(wait).unwrap(), (true,None));
    log.finish();
    assert_eq!(rx.recv_timeout(wait).unwrap(), (false,None));
}

#[test]
fn raw_log_visits_masked_ranges_without_a_range_vector() {
    let mask = Arc::new(Patterns::compile(&[]).0);
    let mut stream = Stream::new(Mode::RawBytes, Some(mask));
    let input = "token=example ".repeat(128);
    let mut out = Vec::new();
    let mut emit = || {
        out.clear();
        stream.feed(input.as_bytes(), &mut out).unwrap();
        stream.finish(&mut out).unwrap();
    };
    emit();
    let (calls, growth, bytes) = crate::session_writer::allocations(emit);
    assert_eq!(out, "token=[redacted] ".repeat(128).as_bytes());
    eprintln!("WIRE raw mask calls={calls} growth={growth} bytes={bytes}");
    assert_eq!(growth, 0);
}

#[test]
fn a_log_begun_inside_a_key_hides_the_rest_of_it() {
    let dir = crate::test_dir::TestDir::new("log");
    let (events, rx) = bounded(4);
    let log = Log::new(Some(dir.clone()), Arc::new(move |_, active, error| { events.send((active, error)).unwrap(); }));
    let wait = Duration::from_secs(5);
    let key = "MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcw";
    log.set(Some(Job { patterns: Some(Arc::new(Patterns::compile(&[]).0)), pem: PemState::after(&["-----BEGIN PRIVATE KEY-----", key]), ..raw_job() }), 0);
    log.record(format!("{key}\r\n-----END PRIVATE KEY-----\r\nREADME\r\n").as_bytes());
    log.set(None, 0);
    assert_eq!(rx.recv_timeout(wait).unwrap(), (true, None));
    assert_eq!(rx.recv_timeout(wait).unwrap(), (false, None));
    assert_eq!(std::fs::read_to_string(dir.join("logs/test.log")).unwrap(), "[redacted]\r\n[redacted]\r\nREADME\r\n");
}

#[test]
fn switching_the_mask_keeps_the_state_of_a_key() {
    let mask = Some(Arc::new(Patterns::compile(&[]).0));
    let begin = "-----BEGIN PRIVATE KEY-----\n";
    let key = "MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcw\n";
    let end = "-----END PRIVATE KEY-----\n";
    for mode in [Mode::PlainText, Mode::RawBytes] { for size in [1, 7, 4096] {
        let logged = |initial: PemState, steps: &[(bool, String)]| {
            let mut stream = Stream::new(mode, None);
            stream.pem = initial;
            let mut out = Vec::new();
            for (masked, text) in steps {
                stream.set_mask(mask.clone().filter(|_| *masked));
                for part in text.as_bytes().chunks(size) { stream.feed(part, &mut out).unwrap(); }
            }
            stream.finish(&mut out).unwrap();
            String::from_utf8(out).unwrap()
        };
        let inside = PemState::after(&["-----BEGIN PRIVATE KEY-----"]);
        let names = "README\nsrc\n";
        assert_eq!(logged(inside, &[(false, format!("{key}{end}")), (true, names.into())]), format!("{key}{end}{names}"), "{mode:?} {size}");
        assert_eq!(logged(PemState::default(), &[(true, format!("{begin}{key}")), (false, end.into()), (true, names.into())]), format!("[redacted]\n[redacted]\n{end}{names}"), "{mode:?} {size}");
        assert_eq!(logged(PemState::default(), &[(false, format!("{begin}{key}")), (true, format!("{key}{end}{names}"))]), format!("{begin}{key}[redacted]\n[redacted]\n{names}"), "{mode:?} {size}");
        assert_eq!(logged(PemState::default(), &[(false, format!("\x1b[1m{}\x1b[0m\n", begin.trim_end())), (true, key.into())]).lines().last(), Some("[redacted]"), "{mode:?} {size}");
        let token = logged(PemState::default(), &[(false, "a token=exam".into()), (true, "ple\nnext\n".into())]);
        assert!(!token.contains("ple") && token.ends_with("[redacted]\nnext\n"), "{mode:?} {size} {token}");
        assert_eq!(logged(PemState::default(), &[(false, format!("{}\nshort", "x".repeat(LIMIT + 5))), (true, " line\n".into())]).lines().last(), Some("short line"), "{mode:?} {size}");
    } }
}

#[test]
fn a_log_masks_the_rest_of_the_line_it_begins_in() {
    let mask = Some(Arc::new(Patterns::compile(&[]).0));
    for mode in [Mode::PlainText, Mode::RawBytes] { for size in [1, 4096] {
        let logged = |begun: &str, text: &str| {
            let mut stream = Stream::new(mode, mask.clone());
            stream.begin(PemState::default(), begun.into());
            let mut out = Vec::new();
            for part in text.as_bytes().chunks(size) { stream.feed(part, &mut out).unwrap(); }
            stream.finish(&mut out).unwrap();
            String::from_utf8(out).unwrap()
        };
        assert_eq!(logged("-----BEGIN PRIV", "ATE KEY-----\nMIIEvQ\n-----END PRIVATE KEY-----\nREADME\n"), "[redacted]\n[redacted]\n[redacted]\nREADME\n");
        assert_eq!(logged("token=abc", "defghi next\ntwo"), "[redacted] next\ntwo");
        assert_eq!(logged("界 $ ", "ls\nREADME"), "ls\nREADME");
        assert_eq!(logged("$ token=abc", "\ntwo"), "\ntwo");
        assert_eq!(logged("$ ", ""), "");
        assert_eq!(logged("$ ", "\x1b[2;1H-----BEGIN PRIVATE KEY-----\nMIIEvQ\n").lines().last(), Some("[redacted]"));
        if mode == Mode::PlainText {
            assert_eq!(logged("50%", "\rdone\n"), "done\n");
            assert_eq!(logged("$ é", "\x08\x08x\n"), "xé\n");
        }
    } }
}
