use super::*;

#[tokio::test]
async fn two_slow_tree_walks_do_not_stop_ssh_or_cancel() {
    let network = std::thread::current().id();
    let (seen, mut entered) = tokio::sync::mpsc::unbounded_channel();
    let (release, locked) = crossbeam_channel::bounded::<()>(0);
    let cancel = Notify::new();
    let start = || {
        let (seen, locked) = (seen.clone(), locked.clone());
        cancellable(Some(&cancel), move |stop| {
            let on_network = std::thread::current().id() == network;
            seen.send(on_network).unwrap();
            if !on_network { let _ = locked.recv(); }
            if crate::sftp::cancelled(stop) { Err("cancelled".into()) } else { Ok(()) }
        })
    };
    let tasks = async { tokio::join!(start(), start()) };
    tokio::pin!(tasks);
    tokio::select! {
        biased;
        _ = &mut tasks => {}
        _ = async { for _ in 0..2 { assert!(!entered.recv().await.unwrap()); } } => {}
    }
    assert!(entered.is_empty());
    assert_eq!(tokio::spawn(async { 42 }).await.unwrap(), 42);
    cancel.notify_waiters();
    tokio::select! {
        biased;
        _ = &mut tasks => panic!("a walk returned before the blocked read finished"),
        _ = std::future::ready(()) => {}
    }
    drop(release);
    let (first, second) = tasks.await;
    assert_eq!(first.unwrap_err(), "cancelled");
    assert_eq!(second.unwrap_err(), "cancelled");
}
