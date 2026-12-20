use super::*;
use std::sync::Mutex;

struct Sink(Arc<Mutex<Vec<u8>>>, Box<dyn Fn() + Send>);

impl Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        (self.1)();
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}

fn dialogue(action: impl Fn(&Prompts) + Send + 'static) -> (bool, Vec<u8>) {
    let terminal = Arc::new(aster_vt::FairMutex::new(aster_vt::Terminal::new(aster_vt::Size::new(80, 5), Default::default(), Arc::new(|_| {}))));
    let bytes = Arc::new(Mutex::new(Vec::new()));
    let prompts = Prompts::new();
    assert!(prompts.reserve());
    let signal = prompts.clone();
    let screen = terminal.clone();
    let sink = Sink(bytes.clone(), Box::new(move || {
        screen.lock().feed(b"\rAster-1: ");
        signal.output();
        action(&signal);
    }));
    let mut writer = Writer { writer: Box::new(sink), raw: None, keys: None, transfer: None, protected: None, terminal, prompts };
    let env = Prepared { command: "ask\r".into(), reads: vec![("Aster-1".into(), "sample".into())] };
    let result = writer.environment(env).unwrap();
    let sent = bytes.lock().unwrap().clone();
    (result, sent)
}

#[test]
fn competing_input_and_close_cancel_hidden_reads() {
    assert_eq!(dialogue(|_| {}), (true, b"ask\rsample\r".to_vec()));
    assert_eq!(dialogue(|gate| { assert!(gate.cancel()); }), (false, b"ask\r".to_vec()));
    assert_eq!(dialogue(|gate| { assert!(!gate.reserve()); }), (false, b"ask\r".to_vec()));
    assert_eq!(dialogue(Prompts::close), (false, b"ask\r".to_vec()));
}

#[test]
fn stale_prompt_and_expired_deadline_do_not_authorize_input() {
    let terminal = Arc::new(aster_vt::FairMutex::new(aster_vt::Terminal::new(aster_vt::Size::new(80, 5), Default::default(), Arc::new(|_| {}))));
    terminal.lock().feed(b"Aster-1");
    let prompts = Prompts::new();
    assert!(prompts.reserve());
    let mut writer = Writer { writer: Box::new(io::sink()), raw: None, keys: None, transfer: None, protected: None, terminal, prompts };
    let env = Prepared { command: "ask\r".into(), reads: vec![("Aster-1".into(), "sample".into())] };
    assert!(!writer.environment(env).unwrap());
    assert!(!writer.prompts.confirm(&writer.terminal, "Aster-1", b"sample", Instant::now(), Instant::now));
}

#[derive(Default)]
struct Writes {
    lengths: Vec<usize>,
    flushes: usize,
    bytes: Vec<u8>,
}

struct Counted(Arc<Mutex<Writes>>);

impl Write for Counted {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let mut writes = self.0.lock().unwrap();
        writes.lengths.push(data.len());
        writes.bytes.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.lock().unwrap().flushes += 1;
        Ok(())
    }
}

fn output_for(writes: Arc<Mutex<Writes>>) -> Writer {
    let terminal = Arc::new(aster_vt::FairMutex::new(aster_vt::Terminal::new(aster_vt::Size::new(80, 5), Default::default(), Arc::new(|_| {}))));
    Writer { writer: Box::new(Counted(writes)), raw: None, keys: None, transfer: None, protected: None, terminal, prompts: Prompts::new() }
}

#[test]
fn direct_transfer_confirms_flush_and_skips_cancelled_blocks() {
    use aster_proto::transfer_write::{Transfer, WriteWindow};
    struct Raw(Arc<Mutex<WriteWindow>>, Arc<Mutex<Vec<u8>>>);
    impl Write for Raw {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            self.1.lock().unwrap().extend_from_slice(data);
            Ok(data.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            assert!(self.0.lock().unwrap().try_recv().is_err());
            Err(io::ErrorKind::WriteZero.into())
        }
    }
    let mut output = output_for(Default::default());
    let window = Arc::<Mutex<WriteWindow>>::default();
    let bytes = Arc::<Mutex<Vec<u8>>>::default();
    output.raw = Some(Box::new(Raw(window.clone(), bytes.clone())));
    let (tx, rx) = bounded(2);
    let first = Transfer::new(1);
    tx.send(Out::Block(vec![1], window.lock().unwrap().try_reserve(&first, 1).unwrap())).unwrap();
    first.cancel();
    drop(tx);
    output.run(rx, false).unwrap();
    assert_eq!(window.lock().unwrap().try_recv().unwrap().outcome, Err(io::ErrorKind::Interrupted));
    let (tx, rx) = bounded(1);
    tx.send(Out::Block(vec![2], window.lock().unwrap().try_reserve(&Transfer::new(2), 1).unwrap())).unwrap();
    drop(tx);
    assert_eq!(output.run(rx, false).unwrap_err().kind(), io::ErrorKind::WriteZero);
    assert_eq!(window.lock().unwrap().try_recv().unwrap().outcome, Err(io::ErrorKind::WriteZero));
    assert_eq!(*bytes.lock().unwrap(), [2]);
}

#[test]
fn ready_key_bursts_count_writes_without_delaying_the_first_key() {
    let writes = Arc::new(Mutex::new(Writes::default()));
    let mut output = output_for(writes.clone());
    for _ in 0..2000 {
        let (tx, rx) = bounded(50);
        for byte in 0..50 { tx.send(Out::Keys(vec![byte])).unwrap(); }
        drop(tx);
        output.run(rx, true).unwrap();
    }
    let sent = writes.lock().unwrap();
    eprintln!("keys=100000 bursts=2000 writes={} flushes={}", sent.lengths.len(), sent.flushes);
    assert_eq!(sent.bytes, (0..50).cycle().take(100000).collect::<Vec<_>>());
    assert_eq!(sent.lengths, vec![50; 2000]);
    assert_eq!(sent.flushes, 2000);
}

#[test]
fn key_batches_respect_limits_raw_writes_and_protected_input() {
    for batch in [false, true] {
        let writes = Arc::new(Mutex::new(Writes::default()));
        let mut output = output_for(writes.clone());
        let (tx, rx) = bounded(12);
        for item in [Out::Keys(vec![1; 4095]), Out::Keys(vec![2; 2]), Out::Keys(vec![3]),
            Out::Protected(vec![4]), Out::Keys(vec![5]), Out::Abort(vec![6]), Out::Keys(vec![7])] {
            tx.send(item).unwrap();
        }
        tx.send(Out::Keys(vec![8])).unwrap();
        drop(tx);
        output.run(rx, batch).unwrap();
        let sent = writes.lock().unwrap();
        assert_eq!(&sent.bytes[4095..], [2, 2, 3, 4, 5, 6, 7, 8]);
        let expected = if batch { vec![4095, 3, 1, 1, 1, 2] } else { vec![4095, 2, 1, 1, 1, 1, 1, 1] };
        assert_eq!(sent.lengths, expected);
    }
}

#[test]
fn one_key_is_written_while_the_channel_is_still_open() {
    let (tx, rx) = bounded(1);
    let (done, flushed) = bounded(1);
    let writes = Arc::new(Mutex::new(Vec::new()));
    let mut output = output_for(Arc::default());
    output.writer = Box::new(Sink(writes.clone(), Box::new(move || done.send(()).unwrap())));
    let worker = std::thread::spawn(move || output.run(rx, true));
    tx.send(Out::Keys(vec![42])).unwrap();
    flushed.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(*writes.lock().unwrap(), [42]);
    drop(tx);
    worker.join().unwrap().unwrap();
}

#[test]
fn prompt_expiring_during_confirmation_does_not_authorize_protected_input() {
    let output = output_for(Default::default());
    let start = Instant::now();
    let deadline = start + Duration::from_secs(10);
    let time = std::cell::Cell::new(start);
    assert!(output.prompts.reserve());
    output.terminal.lock().feed(b"Aster-1: ");
    output.prompts.output();
    assert!(!output.prompts.confirm(&output.terminal, "Aster-1", b"sample", deadline, || time.replace(deadline)));
    assert!(!output.terminal.lock().private_input());
}

#[test]
fn cancellation_during_confirmation_leaves_echo_protection_disarmed() {
    let output = output_for(Default::default());
    let start = Instant::now();
    let checking = std::cell::Cell::new(false);
    assert!(output.prompts.reserve());
    output.terminal.lock().feed(b"Aster-1");
    output.prompts.output();
    let now = || {
        if checking.replace(true) { assert!(output.prompts.cancel()); }
        start
    };
    assert!(!output.prompts.confirm(&output.terminal, "Aster-1", b"sample", start + Duration::from_secs(10), now));
    assert!(!output.terminal.lock().private_input());
}

#[test]
fn releasing_a_cancelled_prompt_never_reopens_a_closed_session() {
    let prompts = Prompts::new();
    assert!(prompts.reserve());
    prompts.cancel();
    prompts.release();
    assert!(prompts.reserve());
    prompts.close();
    prompts.release();
    assert!(!prompts.reserve());
}

include!("../../aster-platform/test/allocations.rs");

#[test]
fn ready_key_batches_do_not_grow_the_first_vector() {
    let mut output = output_for(Arc::default());
    output.writer = Box::new(io::sink());
    let mut growths = 0;
    let mut bytes = 0;
    for _ in 0..2000 {
        let (tx, rx) = bounded(50);
        for byte in 0..50 { tx.send(Out::Keys(vec![byte])).unwrap(); }
        drop(tx);
        let (_, grew, allocated) = allocations(|| output.run(rx, true).unwrap());
        growths += grew;
        bytes += allocated;
    }
    eprintln!("key_growths={growths} allocated_bytes={bytes}");
    assert_eq!((growths, bytes), (0, 0));
}
