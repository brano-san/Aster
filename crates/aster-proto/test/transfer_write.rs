use super::*;

#[test]
fn transfer_cancellation_is_scoped_and_dropped_writes_disconnect() {
    let a = Transfer::new(1);
    let (first, rx) = a.block();
    let (second, _) = a.block();
    let (next, _) = Transfer::new(2).block();
    a.cancel();
    assert!(first.cancelled() && second.cancelled());
    assert_eq!(second.id(), 1);
    assert!(!next.cancelled());
    drop(first);
    assert!(rx.recv().is_err());
}
