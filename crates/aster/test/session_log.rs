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
        profile: String::new(), host: String::new(), patterns: None }
}

#[test]
fn full_log_drains_accepted_bytes_before_reporting_stop_or_overflow() {
    for overflow in [false, true] {
        let dir = std::env::temp_dir().join(format!("aster-log-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir(&dir).unwrap();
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
        std::fs::remove_dir_all(dir).unwrap();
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
    let dir = std::env::temp_dir().join(format!("aster-restart-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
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
    std::fs::remove_dir_all(dir).unwrap();
    assert_eq!(workers, 1);
    assert_eq!(admitted, 1);
}

#[test]
fn idle_log_disarms_after_flush() {
    let start = Instant::now();
    let mut next = flush_deadline(start, true);
    let mut flushes = 0;
    for tick in 1..=60 {
        let now = start + Duration::from_secs(tick);
        if next.is_some_and(|at| now >= at) {
            flushes += 1;
            next = flush_deadline(now, false);
        }
    }
    eprintln!("idle_seconds=60 scheduled_flushes={flushes}");
    assert_eq!(flushes, 1);
    assert_eq!(next, None);
}

#[test]
fn private_exports_use_platform_creation() {
    let dir = std::env::temp_dir().join(format!("aster-sharing-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir(&dir).unwrap();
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
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(exclusive);
}
