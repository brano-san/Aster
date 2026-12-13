use super::*;

#[test]
fn oversize_output_cannot_block_replies_or_retain_its_allocation() {
    let mut queue = Queue::default();
    let data = Vec::with_capacity(MAX_BYTES + 1);
    assert!(queue.push((1, 0, VtEvent::Control(Event::Output(4, data)))));
    assert!(queue.skipped && queue.messages.is_empty());
    for _ in 0..MAX_EVENTS + 2 { queue.push((1, 0, VtEvent::Bell)); }
    assert_eq!(queue.messages.len(), MAX_EVENTS);
    queue.push((2, 1, VtEvent::Write(vec![1])));
    assert!(matches!(queue.extract(2).as_slice(), [(2, 1, VtEvent::Write(_))]));
    assert_eq!(queue.messages.len(), MAX_EVENTS);
}
