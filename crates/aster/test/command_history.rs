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
        let request = Request { job: Job::Append(window, command(8)), deadline: Instant::now(), budget: budget.clone(), reserved: 0 };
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
        let Reply::Loaded(1, 23, Ok(rows)) = reply else { panic!() };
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
    for id in 0..4096 { queue.send(Job::Read(1, id)).unwrap(); }
    assert!(queue.send(Job::Read(1, 4096)).is_err());
    let first = rx.recv().unwrap();
    assert!(queue.send(Job::Read(1, 4096)).is_err());
    drop(first);
    queue.send(Job::Read(1, 4097)).unwrap();
    assert_eq!(rx.len(), 4096);
    drop(rx);
    assert!(queue.send(Job::Append(1, command(8))).is_err());
    assert_eq!(queue.budget.bytes.load(Ordering::Relaxed), 0);
    assert_eq!(queue.budget.jobs.load(Ordering::Relaxed), 0);
    assert_eq!(reserved, 0);
}
