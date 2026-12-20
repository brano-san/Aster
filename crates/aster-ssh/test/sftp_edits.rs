use super::*;

#[tokio::test]
async fn pending_edits_are_bounded_and_expire() {
    let queue = std::sync::Arc::default();
    let client = ReadClient::new(std::sync::Arc::clone(&queue));
    client.require_edit_claims();
    let cancel = CancellationToken::new();
    let edits = &queue.edits;
    let mut held: Vec<_> = (0..MAX_PENDING as u64).map(|id| edits.reserve(id, &cancel).unwrap()).collect();
    assert!(edits.reserve(100, &cancel).is_err());
    let slot = held.pop().unwrap();
    let id = slot.id;
    let path = Path::new("local");
    let (tx, _rx) = crossbeam_channel::unbounded();
    assert!(slot.hand_over(&tx, path, &cancel, Duration::ZERO).await.is_err());
    assert!(!client.claim_edit(id, path));
    let slot = edits.reserve(100, &cancel).unwrap();
    edits.revoke(100);
    assert!(slot.hand_over(&tx, path, &cancel, Duration::ZERO).await.is_err());
    let slot = edits.reserve(101, &cancel).unwrap();
    edits.close();
    assert!(slot.hand_over(&tx, path, &cancel, Duration::ZERO).await.is_err());
}
