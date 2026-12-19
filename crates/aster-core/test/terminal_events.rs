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

#[test]
fn adjacent_device_replies_are_batched_and_charged_without_reordering() {
    let mut queue = Queue::default();
    for i in 0..8192 { queue.push((1, 0, VtEvent::Write(vec![i as u8; 8]))); }
    assert_eq!(queue.messages.len(), 1);
    assert_eq!(queue.bytes, 65536);
    queue.push((1, 0, VtEvent::Write(vec![7])));
    queue.push((2, 0, VtEvent::Write(vec![8])));
    queue.push((2, 1, VtEvent::Write(vec![9])));
    queue.push((2, 1, VtEvent::CloseNotification("id".into())));
    queue.push((2, 1, VtEvent::Write(vec![10])));
    assert_eq!(queue.messages.len(), 6);
    let Some((_, _, VtEvent::Write(data))) = queue.pop() else { panic!() };
    assert!(data.as_chunks::<8>().0.iter().enumerate().all(|(i, part)| *part == [i as u8; 8]));
    assert_eq!(queue.bytes, 6);
    assert_eq!(queue.extract(2).len(), 4);
    assert_eq!(queue.bytes, 1);
    queue.pop();
    assert_eq!(queue.bytes, 0);
}

#[test]
fn latest_title_wins() {
    let mut queue = Queue::default();
    for i in 0..=MAX_EVENTS {
        assert_eq!(queue.push((1, 0, VtEvent::Title(i.to_string()))), i == 0);
    }
    assert_eq!(queue.messages.len(), 1);
    assert!(matches!(queue.messages.back(), Some((1, 0, VtEvent::Title(s))) if *s == MAX_EVENTS.to_string()));
    assert!(!queue.skipped);
    assert!(!queue.push((1, 0, VtEvent::ResetTitle)));
    assert_eq!(queue.bytes, 0);
    queue.push((1, 1, VtEvent::Title("first".into())));
    queue.push((2, 1, VtEvent::Title("second".into())));
    queue.push((2, 1, VtEvent::Bell));
    queue.push((2, 1, VtEvent::Title("last".into())));
    queue.push((2, 1, VtEvent::Title(String::with_capacity(MAX_BYTES))));
    assert!(queue.skipped);
    assert_eq!(queue.messages.len(), 5);
    assert_eq!(queue.bytes, 15);
    while queue.pop().is_some() {}
    assert_eq!(queue.bytes, 0);
}
