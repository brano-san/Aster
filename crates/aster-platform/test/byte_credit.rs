use super::*;

#[test]
fn reservations_reject_overflow_and_return_exact_bytes() {
    let used = Arc::default();
    let credit = Credit::reserve(&used, 10, 10).unwrap();
    assert!(Credit::reserve(&used, 1, 10).is_none());
    assert!(Credit::reserve(&used, usize::MAX, usize::MAX).is_none());
    assert!(Credit::reserve(&used, 0, 10).is_some());
    drop(credit);
    assert_eq!(used.load(Ordering::Relaxed), 0);
}
