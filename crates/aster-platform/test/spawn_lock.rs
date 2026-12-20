use super::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

#[test]
fn spawns_wait_while_inheritable_handles_exist_and_run_together_otherwise() {
    let creating = Arc::new(AtomicBool::new(false));
    let (entered, wait_entered) = std::sync::mpsc::channel();
    let spawner = {
        let creating = creating.clone();
        std::thread::spawn(move || {
            wait_entered.recv().unwrap();
            shared(|| creating.load(Ordering::SeqCst))
        })
    };
    exclusive(|| {
        creating.store(true, Ordering::SeqCst);
        entered.send(()).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        creating.store(false, Ordering::SeqCst);
    });
    assert!(!spawner.join().unwrap());
    assert!(shared(shared_from_another_thread));
}

fn shared_from_another_thread() -> bool {
    std::thread::spawn(|| shared(|| true)).join().unwrap()
}
