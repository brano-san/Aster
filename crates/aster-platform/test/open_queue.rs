use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::channel;

#[test]
fn resource_open_recovers_and_reports_failure() {
    static ATTEMPTS: AtomicUsize = AtomicUsize::new(0);
    let queue = Queue::new(|| {
        if ATTEMPTS.fetch_add(1, Ordering::Relaxed) == 0 { Err(io::Error::other("initialization")) } else { Ok(()) }
    }, |path| if path == "bad" { Err(io::ErrorKind::PermissionDenied.into()) } else { Ok(()) });
    let send = |target: &str| {
        let (tx, rx) = channel();
        queue.submit(target, Box::new(move |result| tx.send(result).unwrap()));
        rx
    };
    assert!(send("first").recv().unwrap().is_err());
    send("second").recv().unwrap().unwrap();
    assert_eq!(send("bad").recv().unwrap().unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    let (release, gate) = channel();
    let (entered, wait) = channel();
    queue.submit("hold", Box::new(move |result| {
        entered.send(result).unwrap();
        gate.recv().unwrap();
    }));
    wait.recv().unwrap().unwrap();
    let pending = (0..64).map(|_| send("queued")).collect::<Vec<_>>();
    assert_eq!(send("full").try_recv().unwrap().unwrap_err().kind(), io::ErrorKind::WouldBlock);
    release.send(()).unwrap();
    for response in pending { response.recv().unwrap().unwrap(); }
    assert_eq!(ATTEMPTS.load(Ordering::Relaxed), 2);
    assert_eq!(send("").try_recv().unwrap().unwrap_err().kind(), io::ErrorKind::InvalidInput);
}

#[test]
fn long_lived_document_fixture() {
    if std::env::var_os("ASTER_TEST_OPEN_DOCUMENT").is_some() {
        let _ = std::io::Read::read_exact(&mut std::io::stdin(), &mut [0]);
        std::process::exit(7);
    }
}

#[test]
fn linux_long_lived_open_does_not_block_next_resource() {
    let queue = Queue::new(|| Ok(()), |_| Ok(()));
    let (read, hold) = io::pipe().unwrap();
    let (first, failed) = channel();
    let (second, ready) = channel();
    queue.worker.launch(move || {
        std::process::Command::new(std::env::current_exe()?)
            .args(["--exact","open_queue::tests::long_lived_document_fixture"]).env("ASTER_TEST_OPEN_DOCUMENT","1")
            .stdin(read).stdout(std::process::Stdio::null()).spawn().map(Some)
    }, Box::new(move |result| first.send(result).unwrap()));
    queue.submit("second", Box::new(move |result| second.send(result).unwrap()));
    let limit = std::time::Duration::from_secs(5);
    let response = ready.recv_timeout(limit);
    assert!(failed.try_recv().is_err());
    drop(hold);
    response.unwrap().unwrap();
    assert!(failed.recv_timeout(limit).unwrap().is_err());
}
