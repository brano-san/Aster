use super::*;

#[test]
fn transfer_cancellation_is_scoped_and_dropped_writes_disconnect() {
    let a = Transfer::new(1);
    let mut window = WriteWindow::default();
    let first = window.try_reserve(&a, 1).unwrap();
    let second = window.try_reserve(&a, 2).unwrap();
    let next = window.try_reserve(&Transfer::new(2), 3).unwrap();
    a.cancel();
    assert!(first.cancelled() && second.cancelled());
    assert_eq!(second.id(), 1);
    assert!(!next.cancelled());
    assert_eq!(window.try_reserve(&a, 1), Err(ErrorKind::Interrupted));
    drop(first);
    second.complete(Err(ErrorKind::Interrupted));
    next.clone().complete(Ok(()));
    next.complete(Err(ErrorKind::BrokenPipe));
    for (id, sequence, error) in [(1, 1, Some(ErrorKind::BrokenPipe)), (1, 2, Some(ErrorKind::Interrupted)), (2, 3, None)] {
        let result = window.try_recv().unwrap();
        assert_eq!((result.id, result.sequence, result.outcome.err()), (id, sequence, error));
    }
    assert!(window.try_recv().is_err());
    assert_eq!((window.blocks, window.bytes), (0, 0));
}

#[test]
fn stopped_writer_bounds_queued_payload() {
    let transfer = Transfer::new(1);
    let mut window = WriteWindow::default();
    let mut queue = Vec::new();
    for _ in 0..2048 {
        match window.try_reserve(&transfer, 16384) {
            Ok(receipt) => queue.push((vec![1u8; 16384], receipt)),
            Err(ErrorKind::WouldBlock) => {}
            Err(other) => panic!("{other:?}"),
        }
    }
    let bytes = queue.iter().map(|(data, _)| data.len()).sum::<usize>();
    assert_eq!((queue.len(), bytes), (8, 131072));
    transfer.cancel();
    let next = Transfer::new(2);
    assert_eq!(window.try_reserve(&next, 1), Err(ErrorKind::WouldBlock));
    drop(queue);
    assert_eq!(window.try_reserve(&next, 0), Err(ErrorKind::WouldBlock));
    for _ in 0..8 { assert_eq!(window.try_recv().unwrap().outcome, Err(ErrorKind::BrokenPipe)); }
    assert_eq!(window.try_reserve(&next, usize::MAX), Err(ErrorKind::InvalidInput));
    let full = window.try_reserve(&next, MAX_BYTES).unwrap();
    assert_eq!(window.try_reserve(&next, 1), Err(ErrorKind::WouldBlock));
    full.complete(Ok(()));
    window.try_recv().unwrap().outcome.unwrap();
    assert_eq!((window.blocks, window.bytes), (0, 0));
}
