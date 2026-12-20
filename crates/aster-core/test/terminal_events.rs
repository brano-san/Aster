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

#[test]
fn batched_drain_stops_at_control() {
    let mut queue = Queue::default();
    queue.push((1, 0, VtEvent::Title("first".into())));
    queue.push((2, 0, VtEvent::Write(vec![2])));
    queue.push((1, 0, VtEvent::Control(Event::Exit)));
    queue.push((1, 1, VtEvent::Write(vec![3])));
    let mut group = Vec::new();
    queue.take_group(&mut group, BATCH);
    assert!(matches!(group.as_slice(), [(1, 0, VtEvent::Title(_)), (2, 0, VtEvent::Write(_))]));
    group.clear();
    queue.take_group(&mut group, BATCH);
    assert_eq!(group, [(1, 0, VtEvent::Control(Event::Exit))]);
    queue.push((2, 0, VtEvent::ResetTitle));
    assert_eq!(queue.extract(1), [(1, 1, VtEvent::Write(vec![3]))]);
    group.clear();
    queue.take_group(&mut group, BATCH);
    assert_eq!(group, [(2, 0, VtEvent::ResetTitle)]);
    assert_eq!(queue.bytes, 0);
}

#[test]
fn mixed_drain_preserves_budget_generation_and_wake() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let mut app = crate::support::ready(Default::default());
    let id = app.focused_pane().unwrap();
    let generation = app.panes[&id].generation;
    let wakes = Arc::new(AtomicUsize::new(0));
    let counter = wakes.clone();
    app.wake = Arc::new(move || { counter.fetch_add(1, Ordering::Relaxed); });
    {
        let mut queue = app.events.lock().unwrap();
        queue.skipped = true;
        for i in 0..128 {
            queue.push((id, generation, VtEvent::Title(i.to_string())));
            queue.push((id, generation, VtEvent::Write(vec![i])));
        }
        queue.push((id, generation + 1, VtEvent::ResetTitle));
    }
    app.drain_terminal_events();
    assert_eq!(wakes.load(Ordering::Relaxed), 1);
    assert!(app.tab_toast.is_some());
    let replies = app.take_effects().into_iter().filter_map(|e| match e {
        crate::app::Effect::Write { bytes, .. } => Some(bytes[0]),
        _ => None,
    }).collect::<Vec<_>>();
    assert_eq!(replies, (0..128).collect::<Vec<_>>());
    {
        let queue = app.events.lock().unwrap();
        assert_eq!(queue.messages.len(), 1);
        assert!(!queue.skipped);
        assert!(queue.spare.is_empty() && queue.spare.capacity() >= GROUP);
    }
    app.drain_terminal_events();
    assert!(app.events.lock().unwrap().messages.is_empty());
    assert_eq!(app.panes[&id].title.as_deref(), Some("127"));
    assert_eq!(wakes.load(Ordering::Relaxed), 1);
}
