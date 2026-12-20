use super::*;

#[tokio::test]
async fn two_slow_tree_walks_do_not_stop_ssh_or_cancel() {
    let network = std::thread::current().id();
    let (seen, mut entered) = tokio::sync::mpsc::unbounded_channel();
    let (release, locked) = crossbeam_channel::bounded::<()>(0);
    let cancel = CancellationToken::new();
    let start = || {
        let (seen, locked) = (seen.clone(), locked.clone());
        cancellable(Some(&cancel), move |stop| {
            let on_network = std::thread::current().id() == network;
            seen.send(on_network).unwrap();
            if !on_network { let _ = locked.recv(); }
            if stop.is_cancelled() { Err("cancelled".into()) } else { Ok(()) }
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
    cancel.cancel();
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

#[tokio::test]
async fn cancelled_slot_wait_never_starts_the_worker() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let slots = Arc::new(Semaphore::new(1));
    let held = slots.acquire().await.unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let cancel = CancellationToken::new();
    let work = TEST_SLOTS.scope(slots.clone(), cancellable(Some(&cancel), move |_| {
        count.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }));
    tokio::pin!(work);
    tokio::select! {
        biased;
        _ = &mut work => panic!(),
        _ = std::future::ready(()) => {}
    }
    cancel.cancel();
    let result = tokio::time::timeout(std::time::Duration::from_secs(5), work).await.unwrap();
    assert_eq!(result, Err("cancelled".into()));
    drop(held);
    assert_eq!(slots.available_permits(), 1);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}
