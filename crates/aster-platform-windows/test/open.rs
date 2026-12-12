use super::*;

#[test]
fn resources_open_off_thread_in_submission_order() {
    let (tx, rx) = std::sync::mpsc::channel();
    let queue = start(move |path| tx.send((std::thread::current().id(), path.to_owned())).unwrap()).unwrap();
    queue.try_send("first path".into()).unwrap();
    queue.try_send("second path".into()).unwrap();
    drop(queue);
    let calls: Vec<_> = rx.into_iter().collect();
    assert_eq!(calls.len(), 2);
    assert_ne!(calls[0].0, std::thread::current().id());
    assert_eq!(calls[0].0, calls[1].0);
    assert_eq!((&*calls[0].1, &*calls[1].1), ("first path", "second path"));
}
