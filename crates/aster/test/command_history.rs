use super::*;
use crossbeam_channel::bounded;
use aster_vt::{CommandTiming, CompletedCommand};

#[test]
fn append_repairs_partial_tail_and_compacts_a_full_journal() {
    let dir = std::env::temp_dir().join(format!("aster-history-test-{}-{}", std::process::id(), SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut store = Store { path: dir.join("history.jsonl"), stamp: None, reported_bad: 0 };
    let entry = Entry { command: CompletedCommand { text: "echo".into(), exit: Some(0), timing: CommandTiming::default() }, profile: "p".into(), host: None };
    let line = serde_json::to_string(&entry).unwrap() + "\n";
    std::fs::write(&store.path, format!("{line}invalid\n{line}{{")).unwrap();
    store.append(&[&entry], Instant::now() + LOCK_WAIT).unwrap();
    assert_eq!(store.read(Instant::now() + LOCK_WAIT).unwrap(), vec![entry.clone(); 3]);
    std::fs::write(&store.path, format!("invalid\n{}", line.repeat(CAP))).unwrap();
    store.append(&[&entry], Instant::now() + LOCK_WAIT).unwrap();
    assert!(!std::fs::read_to_string(&store.path).unwrap().contains("invalid"));
    assert_eq!(store.read(Instant::now() + LOCK_WAIT).unwrap().len(), CAP - PRUNE + 1);
    std::fs::remove_file(store.path.with_extension("jsonl.lock")).unwrap();
    std::fs::remove_file(store.path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

thread_local! {
    pub static SYNCS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn command(bytes: usize) -> Entry {
    Entry { command: CompletedCommand { text: "x".repeat(bytes), exit: Some(0), timing: CommandTiming::default() }, profile: String::new(), host: None }
}

#[test]
fn history_busy_lock_bounds_queue_and_shutdown() {
    let (queue, rx) = queue();
    let mut accepted = 0;
    for _ in 0..10_000 {
        if queue.send(Job::Append(1, command(1024))).is_ok() { accepted += 1; }
    }
    assert_eq!(rx.len(), accepted);
    assert_eq!(accepted * 1024, PENDING_BYTES);
    assert_eq!(queue.budget.bytes.load(Ordering::Relaxed), PENDING_BYTES);
    assert!(queue.send(Job::Append(2, command(PENDING_BYTES + 1))).is_err());
    let budget = queue.budget.clone();
    drop(queue);
    drop(rx);
    assert_eq!(budget.bytes.load(Ordering::Relaxed), 0);
    budget.jobs.store(2, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("aster-busy-{}.jsonl", std::process::id()));
    let store = Store { path: path.clone(), stamp: None, reported_bad: 0 };
    let lock = store.lock(Instant::now() + LOCK_WAIT).unwrap();
    let (tx, rx) = bounded(2);
    for window in [1, 2] {
        let request = Request { job: Job::Append(window, command(8)), read: None, deadline: Instant::now(), budget: budget.clone(), reserved: 0 };
        assert!(tx.send(request).is_ok());
    }
    drop(tx);
    let errors = std::cell::RefCell::new(Vec::new());
    run(Some(path.clone()), rx, |reply| {
        let Reply::Error(window, _) = reply else { panic!() };
        errors.borrow_mut().push(window);
    });
    assert_eq!(errors.into_inner(), [1, 2]);
    assert!(!path.exists());
    drop(lock);
    std::fs::remove_file(path.with_extension("jsonl.lock")).unwrap();
    eprintln!("history queued={accepted} command_bytes={}", accepted * 1024);
}

#[test]
fn history_syncs_batches_before_read_and_shutdown() {
    let dir = std::env::temp_dir().join(format!("aster-history-batch-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("history.jsonl");
    let (queue, rx) = queue();
    for index in 0..128 {
        if index == 65 { queue.send(Job::Read(1, 23)).unwrap(); }
        queue.send(Job::Append(1, command(index + 1))).unwrap();
    }
    drop(queue);
    SYNCS.set(0);
    let answered = std::cell::Cell::new(false);
    run(Some(path.clone()), rx, |reply| {
        let Reply::Loaded(1, answer) = reply else { panic!() };
        let Some((23, Ok(rows))) = answer.take() else { panic!() };
        assert_eq!(rows.len(), 65);
        assert_eq!(rows[64], command(65));
        answered.set(true);
    });
    assert!(answered.get());
    let rows = Records::load(&File::open(&path).unwrap()).unwrap().rows;
    assert_eq!(rows.len(), 128);
    assert_eq!(rows.back(), Some(&command(128)));
    eprintln!("history commands=128 syncs={}", SYNCS.get());
    assert_eq!(SYNCS.get(), 3);
    std::fs::remove_file(path.with_extension("jsonl.lock")).unwrap();
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn empty_history_queue_has_no_array_and_reads_return_their_slots() {
    let (queue, rx) = queue();
    let reserved = rx.capacity().unwrap_or(0) * size_of::<Request>();
    eprintln!("request_bytes={} empty_request_bytes={reserved}", size_of::<Request>());
    for id in 0..4096 { queue.send(Job::Read(id, id)).unwrap(); }
    assert!(queue.send(Job::Read(4096, 4096)).is_err());
    let first = rx.recv().unwrap();
    assert!(queue.send(Job::Read(4096, 4096)).is_err());
    drop(first);
    queue.send(Job::Read(4097, 4097)).unwrap();
    assert_eq!(rx.len(), 4096);
    drop(rx);
    assert!(queue.send(Job::Append(1, command(8))).is_err());
    assert_eq!(queue.budget.bytes.load(Ordering::Relaxed), 0);
    assert_eq!(queue.budget.jobs.load(Ordering::Relaxed), 0);
    assert_eq!(reserved, 0);
}

#[test]
fn stalled_history_reader_keeps_one_request_and_one_answer_per_window() {
    let (queue, rx) = queue();
    for id in 0..100 { queue.send(Job::Read(1, id)).unwrap(); }
    let pending = rx.len();
    drop(queue);
    let replies = std::cell::RefCell::new(Vec::new());
    run(None, rx, |reply| replies.borrow_mut().push(reply));
    let replies = replies.into_inner();
    eprintln!("MEASURE history requests={pending} request_bytes={} replies={}", pending * size_of::<Request>(), replies.len());
    assert_eq!((pending, replies.len()), (1, 1));
}

#[test]
fn history_replaces_late_answers_and_preserves_append_boundaries() {
    let (queue, rx) = queue();
    queue.send(Job::Read(1, 1)).unwrap();
    queue.send(Job::Append(1, command(1))).unwrap();
    queue.send(Job::Read(1, 2)).unwrap();
    let first = rx.recv().unwrap().read.clone().unwrap();
    assert!(first.begin(1).is_none());
    assert!(matches!(rx.recv().unwrap().job, Job::Append(..)));
    assert_eq!(first.begin(2), Some(2));
    assert!(first.publish(2, Ok(Arc::new(Vec::new()))));
    queue.send(Job::Read(1, 3)).unwrap();
    assert_eq!(first.begin(3), Some(3));
    assert!(!first.publish(2, Err(String::new())));
    assert!(!first.publish(3, Ok(Arc::new(vec![command(3)]))));
    assert_eq!(first.clone().take(), Some((3, Ok(vec![command(3)]))));
    queue.close(1);
    assert!(!first.publish(3, Ok(Arc::new(Vec::new()))));
}

#[test]
fn history_compaction_flush_failure_preserves_original() {
    struct FailFlush<'a>(&'a mut File);
    impl Write for FailFlush<'_> {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> { self.0.write(data) }
        fn flush(&mut self) -> io::Result<()> {
            assert!(self.0.metadata()?.len() > 0);
            Err(io::Error::other("flush failed"))
        }
    }
    let dir = crate::test_dir::TestDir::new("compact-flush");
    let path = dir.join("history.jsonl");
    std::fs::write(&path, "original").unwrap();
    let error = crate::config_file::write_with(&path, None, |file| write_jsonl(FailFlush(file), &[command(16384)])).unwrap_err();
    assert_eq!(error.to_string(), "flush failed");
    assert_eq!(std::fs::read(&path).unwrap(), b"original");
    assert_eq!(std::fs::read_dir(&*dir).unwrap().count(), 1);
}

#[test]
fn history_compaction_streams_long_rows_in_bounded_writes() {
    #[derive(Default)]
    struct Output { largest: usize, total: usize }
    impl Write for Output {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            self.largest = self.largest.max(data.len());
            self.total += data.len();
            Ok(data.len())
        }
        fn flush(&mut self) -> io::Result<()> { Ok(()) }
    }
    let mut entry = command(16384);
    entry.command.text.push_str("\n\"\\");
    let mut output = Output::default();
    write_jsonl(&mut output, std::iter::repeat_n(&entry, 256)).unwrap();
    assert_eq!(output.total, (serde_json::to_vec(&entry).unwrap().len() + 1) * 256);
    assert!(output.largest <= 64 * 1024);
}
