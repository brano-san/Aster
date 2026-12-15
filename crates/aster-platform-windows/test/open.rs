use super::*;

#[test]
fn resources_open_off_thread_in_submission_order() {
    let (tx, rx) = std::sync::mpsc::channel();
    let queue = Queue::new(initialize, |target| Err(io::Error::other(target.to_owned())));
    for path in ["first path", "second path"] {
        let reply = tx.clone();
        queue.submit(path, Box::new(move |result| reply.send((std::thread::current().id(), result.unwrap_err().to_string())).unwrap()));
    }
    drop(tx);
    drop(queue);
    let calls: Vec<_> = rx.into_iter().collect();
    assert_eq!(calls.len(), 2);
    assert_ne!(calls[0].0, std::thread::current().id());
    assert_eq!(calls[0].0, calls[1].0);
    assert_eq!((&*calls[0].1, &*calls[1].1), ("first path", "second path"));
}
