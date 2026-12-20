use super::*;

#[test]
fn wakes_at_frame_intervals_and_only_yields_for_a_stale_frame() {
    let start = Instant::now();
    let ms = Duration::from_millis;
    let mut pacer = Pacer::default();
    assert_eq!(pacer.delay(start), Duration::ZERO);
    pacer.woke(start);
    assert_eq!(pacer.delay(start + ms(3)), ms(5));
    assert_eq!(pacer.delay(start + ms(8)), Duration::ZERO);
    assert!(!Pacer::should_yield(false, || ms(99)));
    assert!(Pacer::should_yield(false, || ms(100)));
    assert!(!Pacer::should_yield(false, || ms(1)));
    assert!(!Pacer::should_yield(true, || panic!("hidden window read the clock")));
}

#[test]
fn a_pending_wake_arrives_after_the_reader_goes_idle() {
    let (tx, rx) = unbounded();
    let flow = OutputFlow::new(move || tx.send(()).unwrap());
    (flow.wake)();
    rx.recv_timeout(Duration::from_secs(2)).unwrap();
    (flow.wake)();
    rx.recv_timeout(Duration::from_secs(2)).unwrap();
}

#[test]
fn raw_output_wraps_in_byte_order_and_keeps_only_the_last_mib() {
    let raw = RawOutput::default();
    raw.append(&vec![0x80; 1024 * 1024 + 7]);
    raw.append(&[0, 0xff, 0x1b]);
    let snapshot = raw.snapshot();
    assert_eq!(snapshot.len(), 1024 * 1024);
    assert!(snapshot[..snapshot.len() - 3].iter().all(|&b| b == 0x80));
    assert_eq!(&snapshot[snapshot.len() - 3..], &[0, 0xff, 0x1b]);
}

#[test]
fn saving_writes_the_requested_snapshot_and_reports_the_path() {
    let dir = std::env::temp_dir().join(format!("aster-0901-save-{}-{}", std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
    let downloads = dir.clone();
    let raw = RawOutput::default();
    raw.append(b"\x1b[31m\x00\xff");
    let vt = aster_vt::Terminal::new(aster_vt::Size::new(512, 4), Default::default(), Arc::new(|_| {}));
    let terminal = Arc::new(aster_vt::FairMutex::new(vt));
    let (tx, rx) = bounded(1);
    raw.save(42, move || Some(downloads), terminal.clone(), Arc::new(move || tx.send(()).unwrap()), None);
    raw.append(b"later");
    rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let path = std::fs::read_dir(&dir).unwrap().next().unwrap().unwrap().path();
    assert!(path.file_name().unwrap().to_str().unwrap().starts_with("aster-output-42-"));
    assert_eq!(path.extension().unwrap(), "bin");
    assert_eq!(std::fs::read(&path).unwrap(), b"\x1b[31m\x00\xff");
    assert!(terminal.lock().screen_text().contains(&format!("[saved to {}]", path.display())));
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn buffer_export_writes_utf8_and_leaves_previous_exports_intact() {
    let dir = std::env::temp_dir().join(format!("aster-0903-export-{}-{}", std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
    let first = OutputFile::Buffer("one\n界".into()).write(&dir, 7).unwrap();
    let second = OutputFile::Buffer("two".into()).write(&dir, 7).unwrap();
    assert!(first.file_stem().unwrap().to_str().unwrap().strip_prefix("aster-buffer-7-").unwrap().parse::<u128>().is_ok());
    assert_eq!(first.extension().unwrap(), "txt");
    assert_eq!(std::fs::read_to_string(&first).unwrap(), "one\n界");
    assert_eq!(std::fs::read_to_string(&second).unwrap(), "two");
    std::fs::remove_file(first).unwrap();
    std::fs::remove_file(second).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn fixture_export_writes_a_self_contained_replay_file() {
    let dir = std::env::temp_dir().join(format!("aster-fixture-{}-{}", std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
    let downloads = dir.clone();
    let mut vt = aster_vt::Terminal::new(aster_vt::Size::new(80, 5), Default::default(), Arc::new(|_| {}));
    assert!(vt.enable_fixture_recording());
    vt.feed_saved_output(b"restored\r\n");
    vt.resize(aster_vt::Size::new(82, 5));
    vt.feed(b"live");
    let terminal = Arc::new(aster_vt::FairMutex::new(vt));
    let (tx, rx) = bounded(1);
    save_fixture(42, move || Some(downloads), terminal.clone(), Arc::new(move || tx.send(()).unwrap()), None);
    rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let path = std::fs::read_dir(&dir).unwrap().next().unwrap().unwrap().path();
    assert!(path.file_name().unwrap().to_str().unwrap().starts_with("aster-fixture-42-"));
    verify_fixture_file(&path).unwrap();
    assert!(terminal.lock().screen_text().contains("[saved to "));
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn mismatching_fixture_still_returns_a_replayed_grid() {
    let source = include_str!("../../aster-vt/test/fixtures/reflow.json").replace("abcdefgh", "abcdxfgh");
    let view = load_debug_view(aster_core::debug_output::Source::Fixture(source), aster_vt::Size::new(80, 24), Default::default()).unwrap();
    assert!(view.mismatch);
    assert!(view.terminal.debug_dump().contains("abcdefgh"));
}

#[test]
fn idle_tail_is_published_once_and_discarded_after_unrecorded_output() {
    let output = RawOutput::default();
    let now = Instant::now();
    let mut ring = output.0.lock().unwrap();
    ring.update(b"user ",b"s".to_vec(),now);
    ring.publish_idle(now + Duration::from_millis(199));
    assert_eq!(ring.since(0,100).0,b"user ");
    ring.publish_idle(now + Duration::from_millis(200));
    assert_eq!(ring.since(5,100).0,b"s");
    ring.update(b"s!",Vec::new(),now);
    assert_eq!(ring.since(0,100).0,b"user s!");
    ring.update(b"",b"x".to_vec(),now);
    drop(ring);
    output.record_slice(b"service message",b"unrecorded prefix".to_vec(),false);
    assert_eq!(output.snapshot(),b"user s!");
}

#[test]
fn idle_publication_stores_only_new_tail_bytes_and_reuses_committed_history() {
    let now = Instant::now();
    let idle = now + Duration::from_millis(200);
    let mut ring = RawRing::default();
    ring.update(&vec![b'a'; RAW_LIMIT], b"s".to_vec(), now);
    ring.publish_idle(idle);
    ring.update(b"", b"se".to_vec(), now);
    ring.publish_idle(idle);
    ring.publish_idle(idle);
    assert_eq!(ring.tails.iter().map(|t| t.bytes.len()).sum::<usize>(), 2);
    assert_eq!(ring.since(RAW_LIMIT as u64 - 2, 8), (b"aase".to_vec(), 0));
    ring.update(b"se!", Vec::new(), now);
    assert!(ring.tails.is_empty());
    assert_eq!(ring.since(RAW_LIMIT as u64 + 2, 8), (b"!".to_vec(), 0));

    let start = ring.end();
    ring.update(b"", b"sec".to_vec(), now);
    ring.publish_idle(idle);
    ring.update(b"<secret>", Vec::new(), now);
    assert_eq!(ring.since(start, 32), (b"sec<secret>".to_vec(), 0));
    assert_eq!(ring.since(start, 5), (b"cret>".to_vec(), 6));
    ring.update(&vec![b'z'; RAW_LIMIT], Vec::new(), now);
    assert!(ring.tails.is_empty());
}

#[test]
fn transfer_controls_are_processed_even_when_the_writer_is_full() {
    use aster_zmodem::frame::{hex_header, Header, ZRINIT};
    let mut transfer = Transfer::new(PathBuf::new());
    let offer = transfer.input(&hex_header(Header::new(ZRINIT, [0; 4])));
    assert_eq!(offer.note, Some(Note::AwaitingFiles));
    let (writer, output) = unbounded();
    for _ in 0..=64 { writer.send(Out::Keys(Vec::new())).unwrap(); }
    let (commands, rx) = unbounded();
    commands.send(Pump::SendFiles(vec![PathBuf::from("Cargo.toml")])).unwrap();
    commands.send(Pump::Cancel).unwrap();
    commands.send(Pump::Disconnect).unwrap();
    let (notes, events) = unbounded();
    let transfer = Transfers::new(transfer);
    pump_transfers(rx, &transfer, &writer, |out| {
        assert!(!transfer.occupied());
        notes.send(out.note).unwrap();
    }, |_| false);
    assert_eq!(events.try_iter().collect::<Vec<_>>(), [Some(Note::Running), Some(Note::Ended)]);
    assert_eq!(output.len(), 64 + 1);
}

#[test]
fn stuck_reader_does_not_hold_shutdown() {
    let (_reader, drained) = bounded(0);
    let (session, cancelled) = bounded(0);
    struct Idle;
    impl Pty for Idle {
        fn pid(&self) -> u32 { 4 }
        fn resize(&self, _: u16, _: u16) {}
        fn kill(&self) {}
    }
    let pty: Arc<dyn Pty> = Arc::new(Idle);
    let stopped = crate::pty_read::Stop::new(&pty);
    let transfers = Transfers::new(Transfer::new(PathBuf::new()));
    let _turn = transfers.turn();
    assert!(finish_output(drained.clone(), cancelled.clone(), Some(Duration::ZERO), &stopped, None));
    assert!(stopped.stopped());
    assert!(transfers.turn_until(&stopped.cancelled).is_none());
    drop(session);
    assert!(!finish_output(drained, cancelled, None, &crate::pty_read::Stop::new(&pty), None));
}

#[test]
fn upload_failure_is_reported_after_driver_completion() {
    use aster_zmodem::frame::{hex_header, Header, ZRINIT};
    let mut sending = Transfer::new(PathBuf::new());
    sending.input(&hex_header(Header::new(ZRINIT, [0; 4])));
    let transfers = Transfers::new(sending);
    let (writer, output) = unbounded();
    let (commands, rx) = unbounded();
    let (events, notes) = unbounded();
    let wait = Duration::from_secs(5);
    std::thread::scope(|scope| {
        scope.spawn(|| pump_transfers(rx, &transfers, &writer, |out| events.send(out.note).unwrap(), |_| false));
        commands.send(Pump::SendFiles(vec![PathBuf::from("Cargo.toml")])).unwrap();
        assert_eq!(notes.recv_timeout(wait).unwrap(), Some(Note::Running));
        let Out::Block(_, receipt) = output.recv_timeout(wait).unwrap() else { panic!() };
        assert!(transfers.turn().expire(Instant::now() + Duration::from_secs(33)).is_none());
        receipt.complete(Err(io::ErrorKind::BrokenPipe));
        assert_eq!(notes.recv_timeout(wait).unwrap(), Some(Note::Ended));
        commands.send(Pump::Disconnect).unwrap();
    });
}

thread_local! {
    pub static REVERSED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub static SNAPSHOT_COPIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[test]
fn raw_snapshot_copies_only_the_kept_suffix_including_pending_bytes() {
    let output = RawOutput::default();
    assert!(output.snapshot().is_empty());
    output.append(&vec![1; RAW_LIMIT]);
    output.append_with_tail(&[2; 27], vec![3; 4096]);
    let snapshot = output.snapshot();
    assert_eq!(snapshot.len(), RAW_LIMIT);
    assert_eq!(&snapshot[RAW_LIMIT - 4096 - 27..RAW_LIMIT - 4096], &[2; 27]);
    assert!(snapshot[RAW_LIMIT - 4096..].iter().all(|&b| b == 3));
    eprintln!("snapshot pending=4096 copied={}", SNAPSHOT_COPIES.get());
    assert_eq!(SNAPSHOT_COPIES.get(), RAW_LIMIT);
    assert_eq!(snapshot.capacity(), RAW_LIMIT);
    output.append_with_tail(&[], vec![4; RAW_LIMIT + 1]);
    assert_eq!(output.snapshot(), vec![4; RAW_LIMIT]);
}

#[test]
fn raw_ring_plain_suffix_keeps_wrap_and_skipped_counts() {
    let output = RawOutput::default();
    output.append(&vec![1; RAW_LIMIT + 29]);
    output.append(&[2; 27]);
    let ring = output.0.lock().unwrap();
    REVERSED.set(0);
    for _ in 0..1000 {
        let (bytes, skipped) = ring.since(0, 65536);
        assert_eq!(skipped, (RAW_LIMIT + 56 - 65536) as u64);
        assert_eq!(&bytes[65536 - 27..], &[2; 27]);
        assert_eq!(bytes[65536 - 28], 1);
    }
    assert_eq!(ring.since(ring.end() + 1, 200), (Vec::new(), 0));
    assert_eq!(ring.since(0, 0), (Vec::new(), ring.end()));
    eprintln!("ring reads=1000 reversed={}", REVERSED.get());
    assert_eq!(REVERSED.get(), 0);
}

thread_local! {
    pub static PUMP_STARTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn pump_context() -> Ctx {
    let vt = aster_vt::Terminal::new(aster_vt::Size::new(20, 4), Default::default(), Arc::new(|_| {}));
    struct Idle;
    impl Pty for Idle {
        fn pid(&self) -> u32 { 4 }
        fn resize(&self, _: u16, _: u16) {}
        fn kill(&self) {}
    }
    let pty: Arc<dyn Pty> = Arc::new(Idle);
    Ctx {
        stopped: crate::pty_read::Stop::new(&pty),
        pane: 1, window: 1, id: 1, terminal: Arc::new(aster_vt::FairMutex::new(vt)), writer: unbounded().0,
        notes: unbounded().0, prompts: Prompts::new(), raw_output: RawOutput::default(),
        log: crate::session_log::Log::new(None, Arc::new(|_, _, _| {})),
        flow: Arc::new(Mutex::new(Arc::new(OutputFlow::new(|| {})))),
    }
}

#[test]
fn silent_panes_need_no_transfer_thread() {
    let worker = pump_context();
    PUMP_STARTS.set(0);
    for _ in 0..100 {
        let transfer = Arc::new(Transfers::new(Transfer::new(PathBuf::new())));
        drop(start_pump(transfer, worker.clone()));
    }
    eprintln!("transfers idle_panes=100 threads={}", PUMP_STARTS.get());
    assert_eq!(PUMP_STARTS.get(), 0);
    let pump = start_pump(Arc::new(Transfers::new(Transfer::new(PathBuf::new()))), worker);
    for _ in 0..3 { assert!(pump.send(Pump::Recheck)); }
    assert_eq!(PUMP_STARTS.get(), 1);
    assert!(pump.send(Pump::Disconnect));
}

#[test]
fn transfer_retirement_is_atomic_with_queued_control() {
    let pump = start_pump(Arc::new(Transfers::new(Transfer::new(PathBuf::new()))), pump_context());
    let (tx, rx) = unbounded();
    tx.send(Pump::Cancel).unwrap();
    *pump.commands.lock().unwrap() = Some(tx);
    assert!(!pump.retire(&rx));
    assert!(matches!(rx.try_recv(), Ok(Pump::Cancel)));
    assert!(pump.retire(&rx));
    assert!(rx.try_recv().is_err());
    assert!(pump.send(Pump::Recheck));
    assert!(pump.send(Pump::Disconnect));
}

#[test]
fn full_transport_window_does_not_block_cancel() {
    use aster_zmodem::frame::{hex_header, Header, ZRINIT};
    let mut sending = Transfer::new(PathBuf::new());
    sending.input(&hex_header(Header::new(ZRINIT, [0; 4])));
    let transfers = Transfers::new(sending);
    let (writer, output) = unbounded();
    let (events, notes) = unbounded();
    let wait = Duration::from_secs(5);
    std::thread::scope(|scope| {
        let (commands, rx) = unbounded();
        scope.spawn(|| pump_transfers(rx, &transfers, &writer, |out| events.send(out.note).unwrap(), |_| false));
        commands.send(Pump::SendFiles(vec![PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/session.rs")])).unwrap();
        assert_eq!(notes.recv_timeout(wait).unwrap(), Some(Note::Running));
        let Out::Block(_, first) = output.recv_timeout(wait).unwrap() else { panic!() };
        first.complete(Ok(()));
        assert!(transfers.turn().input(&hex_header(Header::at(aster_zmodem::frame::ZRPOS, 0))).pump);
        commands.send(Pump::Advance).unwrap();
        let mut receipts = Vec::new();
        for _ in 0..aster_proto::transfer_write::MAX_BLOCKS {
            let Out::Block(_, receipt) = output.recv_timeout(wait).unwrap() else { panic!() };
            receipts.push(receipt);
        }
        commands.send(Pump::Cancel).unwrap();
        assert_eq!(notes.recv_timeout(wait).unwrap(), Some(Note::Ended));
        assert!(receipts.iter().all(|r| r.cancelled()));
        assert!(output.is_empty());
        commands.send(Pump::Disconnect).unwrap();
    });
}

#[test]
fn unavailable_wake_thread_signals_directly() {
    let (tx, rx) = unbounded();
    crate::worker::fail_after(0);
    let flow = OutputFlow::new(move || tx.send(std::thread::current().id()).unwrap());
    (flow.wake)();
    assert_eq!(rx.try_recv().unwrap(), std::thread::current().id());
}

#[test]
fn output_wake_releases_route_and_reloads_it_for_next_slice() {
    let ctx = pump_context();
    let route = Arc::downgrade(&ctx.flow);
    let (tx, rx) = unbounded();
    let mut next = OutputFlow::new(|| {});
    let second = tx.clone();
    next.wake = Arc::new(move || second.send(2).unwrap());
    let mut first = OutputFlow::new(|| {});
    first.wake = Arc::new(move || {
        tx.send(1).unwrap();
        *route.upgrade().unwrap().try_lock().unwrap() = next.clone().into();
    });
    *ctx.flow.lock().unwrap() = first.into();
    ctx.deliver_slice(&vec![b'x'; FEED_SLICE + 1], true, true);
    assert_eq!(rx.try_iter().collect::<Vec<_>>(), [1, 2]);
}

#[test]
fn moved_output_uses_new_window_and_exit_stays_global() {
    #[derive(Clone)]
    struct Sink(Sender<Option<WindowId>>);
    impl aster_platform::Waker for Sink {
        fn wake(&self) { self.0.send(None).unwrap(); }
        fn wake_window(&self, id: WindowId) { self.0.send(Some(id)).unwrap(); }
    }
    let (tx, rx) = unbounded();
    let ctx = pump_context();
    let original = OutputFlow::for_window(7, Sink(tx.clone()));
    let exit = original.exit.clone();
    *ctx.flow.lock().unwrap() = Arc::new(original);
    ctx.deliver_slice(b"a", false, true);
    assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), Some(7));
    *ctx.flow.lock().unwrap() = Arc::new(OutputFlow::for_window(8, Sink(tx)));
    ctx.deliver_slice(b"b", false, true);
    assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), Some(8));
    exit();
    assert_eq!(rx.try_recv().unwrap(), None);
}

#[derive(Default)]
struct Export {
    calls: usize,
    bytes: usize,
    failed: bool,
}

impl Write for Export {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.calls += 1;
        self.bytes += data.len();
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.failed { return Err(io::Error::other("flush failed")); }
        Ok(())
    }
}

#[test]
fn masked_export_groups_writes_and_propagates_the_last_flush_error() {
    let mask = aster_core::secret_mask::Patterns::compile(&["sensitive".into()]).0;
    let mut counter = Export::default();
    let line = format!("{}\n", "x".repeat(79));
    let input = line.repeat(10_000);
    write_masked(&mask, input.as_bytes(), &mut counter).unwrap();
    assert_eq!(counter.bytes, input.len());
    assert_eq!(counter.calls, input.len().div_ceil(65520));
    counter.failed = true;
    assert_eq!(write_masked(&mask, &b"x"[..], &mut counter).unwrap_err().to_string(), "flush failed");
    let mut bytes = Vec::new();
    write_masked(&mask, "sensitive\r\n\nок".as_bytes(), &mut bytes).unwrap();
    assert_eq!(bytes, "[redacted]\r\n\nок".as_bytes());
}

#[test]
fn export_completion_survives_moving_the_pane_and_closing_its_window() {
    #[derive(Clone)]
    struct Sink(Sender<Option<WindowId>>);
    impl aster_platform::Waker for Sink {
        fn wake(&self) { self.0.send(None).unwrap(); }
        fn wake_window(&self, id: WindowId) { self.0.send(Some(id)).unwrap(); }
    }
    let ctx = pump_context();
    let (tx, rx) = unbounded();
    let (release, gate) = bounded(1);
    let (entered, saving) = bounded(1);
    let wait = Duration::from_secs(5);
    *ctx.flow.lock().unwrap() = Arc::new(OutputFlow::for_window(7, Sink(tx.clone())));
    let completion = ctx.flow.lock().unwrap().completion();
    save_output(1, || None, ctx.terminal.clone(), completion, move || {
        entered.send(()).unwrap();
        gate.recv_timeout(wait).unwrap();
        Err(io::Error::other("export failed"))
    });
    saving.recv_timeout(wait).unwrap();
    *ctx.flow.lock().unwrap() = Arc::new(OutputFlow::for_window(8, Sink(tx)));
    ctx.flow.lock().unwrap().frame_drawn();
    release.send(()).unwrap();
    assert_eq!(rx.recv_timeout(wait).unwrap(), None);
    assert!(ctx.terminal.lock().screen_text().contains("failed"));
}

#[test]
fn archived_output_uses_one_log_message_per_input_slice() {
    let mut measurements = Vec::new();
    for byte in *b"mMS" {
        let mut ctx = pump_context();
        let mut vt = aster_vt::Terminal::new(aster_vt::Size::new(320, 80), Default::default(), Arc::new(|_| {}));
        vt.archive_limit(8);
        ctx.terminal = Arc::new(aster_vt::FairMutex::new(vt));
        let snapshot = ctx.log.pause_writer();
        let bytes = vec![byte; FEED_SLICE];
        ctx.deliver_slice(&bytes, true, false);
        let (messages, written, overflow) = snapshot();
        eprintln!("MEASURE log byte={} messages={messages} bytes={} overflow={overflow}", byte as char, written.len());
        assert_eq!(ctx.raw_output.snapshot(), bytes);
        measurements.push((messages, written == bytes, overflow));
    }
    assert_eq!(measurements, [(1, true, false); 3]);
}

thread_local! {
    static BORROWS: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    static EXPECTED: std::cell::Cell<Option<(usize, usize)>> = const { std::cell::Cell::new(None) };
}

pub(super) fn borrowed(ctx: &Ctx, clean: &[u8]) {
    if BORROWS.get().is_none() { return; }
    assert!(ctx.terminal.try_lock_unfair().is_some());
    assert!(EXPECTED.replace(Some((clean.as_ptr() as usize, clean.len()))).is_none());
}

pub(super) fn recorded(bytes: &[u8]) {
    let Some(count) = BORROWS.get() else { return };
    assert_eq!(EXPECTED.take(), Some((bytes.as_ptr() as usize, bytes.len())));
    BORROWS.set(Some(count+1));
}

#[test]
fn diagnostic_single_filtered_delivery() {
    let ctx = pump_context();
    let mut data = b"hidden\r\n\x1b]133;A\x07".to_vec();
    data.extend(b"\x1b[2S".repeat(12));
    data.resize(FEED_SLICE, b'x');
    let reference = pump_context();
    let log = ctx.log.pause_writer();
    let mut expected = Vec::new();
    BORROWS.set(Some(0));
    for _ in 0..128 {
        reference.terminal.lock().protect_input(b"hidden");
        ctx.terminal.lock().protect_input(b"hidden");
        aster_vt::Terminal::feed_shared(&reference.terminal, &data, |clean, tail| {
            assert!(clean.starts_with(b"<secret>"));
            assert!(tail.is_empty());
            expected.extend_from_slice(clean);
        });
        ctx.deliver_slice(&data, true, false);
    }
    let (messages, written, overflow) = log();
    let calls = BORROWS.take().unwrap();
    assert!(EXPECTED.get().is_none());
    eprintln!("MEASURE borrowed={calls} copied=0");
    assert_eq!((calls, messages, overflow), (128, 128, false));
    assert!(written == expected);
    assert!(ctx.raw_output.snapshot() == expected[expected.len().saturating_sub(RAW_LIMIT)..]);
    ctx.deliver_slice(b"unrecorded", false, false);
    assert!(!ctx.raw_output.snapshot().ends_with(b"unrecorded"));
}

#[test]
fn repeated_export_is_rejected_while_the_destination_is_blocked() {
    let (release, stalled) = unbounded::<()>();
    let (wake, finished) = unbounded();
    let terminal = pump_context().terminal;
    let exports = Exports::default();
    let mut accepted = 0;
    for _ in 0..4 {
        let signal = wake.clone();
        let wait = stalled.clone();
        let output = OutputFile::Buffer("x".repeat(1024 * 1024));
        let notify: Wake = Arc::new(move || { let _ = signal.send(()); });
        if exports.start(42, notify, |wake| output.save(42, move || { let _ = wait.recv(); None }, terminal.clone(), wake)) { accepted += 1; }
    }
    eprintln!("MEASURE stalled exports={accepted} payload_bytes={}", accepted * 1024 * 1024);
    drop(release);
    for _ in 0..accepted { finished.recv_timeout(Duration::from_secs(5)).unwrap(); }
    assert_eq!(accepted, 1);
}

#[test]
fn export_slots_limit_distinct_panes_and_release_on_failure() {
    let exports = Exports::default();
    let slots: Vec<_> = (0..4).map(|id| exports.reserve(id).unwrap()).collect();
    assert!(exports.reserve(4).is_none());
    drop(slots);
    assert!(exports.reserve(4).is_some());
}

#[test]
fn blocked_diagnostic_exports_share_pane_and_global_limits() {
    let (release, stalled) = unbounded::<()>();
    let (wake, finished) = unbounded();
    let terminal = pump_context().terminal;
    let raw = RawOutput::default();
    raw.append(&vec![1; RAW_LIMIT]);
    let exports = Exports::default();
    let mut copies = 0;
    let mut accepted = 0;
    for pane in std::iter::repeat_n(42, 16).chain(1..=4) {
        let signal = wake.clone();
        let wait = stalled.clone();
        let notify: Wake = Arc::new(move || { let _ = signal.send(()); });
        SNAPSHOT_COPIES.set(0);
        if exports.start(pane, notify, |wake| raw.save(pane, move || { let _ = wait.recv(); None }, terminal.clone(), wake, None)) {
            accepted += 1;
        }
        copies += SNAPSHOT_COPIES.get();
        if pane == 42 { assert_eq!(copies, RAW_LIMIT); }
    }
    eprintln!("diagnostics_workers={accepted} copied_bytes={copies}");
    drop(release);
    for _ in 0..accepted { finished.recv_timeout(Duration::from_secs(5)).unwrap(); }
    assert_eq!((accepted, copies), (4, 4 * RAW_LIMIT));
}

#[test]
fn exit_between_output_slices_stops_the_rest_of_the_batch() {
    let ctx = pump_context();
    let stop = ctx.stopped.clone();
    Arc::get_mut(&mut ctx.flow.lock().unwrap()).unwrap().wake = Arc::new(move || stop.cancel());
    ctx.deliver_slice(&vec![b'x'; FEED_SLICE * 3], true, true);
    assert!(ctx.stopped.stopped());
    assert_eq!(ctx.raw_output.snapshot().len(), FEED_SLICE);
    assert!(ctx.stopped.publishing.try_lock().is_ok());
}

#[test]
fn bounded_wake_preserves_a_pending_notification() {
    let (send, wakes) = unbounded();
    let (release, gate) = bounded::<()>(1);
    let flow = OutputFlow::new(move || {
        send.send(()).unwrap();
        let _ = gate.recv();
    });
    (flow.wake)();
    wakes.recv_timeout(Duration::from_secs(5)).unwrap();
    for _ in 1..128 { (flow.wake)(); }
    drop(flow);
    drop(release);
    wakes.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(matches!(wakes.recv_timeout(Duration::from_secs(5)), Err(crossbeam_channel::RecvTimeoutError::Disconnected)));
}

#[test]
fn raw_capacity_irregular() {
    let mut peak = 0;
    for size in [6000, 8191] {
        let mut ring = Buffer::default();
        for step in 0..(RAW_LIMIT * 3 / size) {
            ring.append(&vec![step as u8; size]);
            assert_eq!(ring.bytes.back(), Some(&(step as u8)));
            let first = ((step + 1) * size).saturating_sub(RAW_LIMIT) / size;
            assert_eq!(ring.bytes.front(), Some(&(first as u8)));
        }
        let bytes = ring.bytes.capacity() * size_of::<u8>();
        eprintln!("raw_chunk={size} capacity_bytes={bytes}");
        peak = peak.max(bytes);
    }
    assert!(peak <= RAW_LIMIT);
}

#[test]
fn transfer_end_follows_the_last_queued_reply() {
    use aster_zmodem::frame::{hex_header, Header, ZFIN, ZRQINIT};
    let mut receiving = Transfer::new(PathBuf::new());
    let finish = hex_header(Header::at(ZFIN, 0));
    receiving.input(&[hex_header(Header::at(ZRQINIT, 0)), finish.clone()].concat());
    let transfers = Transfers::new(receiving);
    let (writer, output) = unbounded();
    let (events, notes) = unbounded();
    std::thread::scope(|scope| {
        let (commands, rx) = unbounded();
        scope.spawn(|| pump_transfers(rx, &transfers, &writer, |out| {
            if let Some(note) = out.note { events.send((note, output.len())).unwrap(); }
        }, |_| false));
        commands.send(Pump::Accept).unwrap();
        assert_eq!(notes.recv_timeout(Duration::from_secs(5)).unwrap(), (Note::Ended, 2));
        let Out::Block(_, ready) = output.try_recv().unwrap() else { panic!() };
        let Out::Block(bytes, last) = output.try_recv().unwrap() else { panic!() };
        assert_eq!(bytes, finish);
        ready.complete(Ok(()));
        last.complete(Ok(()));
        commands.send(Pump::Disconnect).unwrap();
    });
}
