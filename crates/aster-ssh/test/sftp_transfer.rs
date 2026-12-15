use super::*;

#[tokio::test]
async fn tree_copy_buffer_is_reused_and_reports_actual_totals() {
    let mut latest = (0, 0);
    let mut progress = |d, t| latest = (d, t);
    let mut transfer = Transfer::new(&mut progress, Some(1));
    assert_eq!(transfer.buffer.capacity(), 0);
    let mut first = None;
    for size in (0..10000).map(|i| if i == 9999 { 3 } else { 1024 }) {
        let data = [42; 1024];
        let mut received = Vec::new();
        transfer.copy(&mut &data[..size], &mut received, Some(size as u64)).await.unwrap();
        assert_eq!(received, &data[..size]);
        let buffer = transfer.buffer.as_ptr();
        assert_eq!(*first.get_or_insert(buffer), buffer);
        assert_eq!(transfer.buffer.capacity(), CHUNK);
    }
    transfer.copy(&mut &b""[..], &mut Vec::new(), Some(0)).await.unwrap();
    let done = transfer.done;
    transfer.finish();
    assert_eq!(done, 9999 * 1024 + 3);
    assert_eq!(latest, (done, done));
}

#[test]
fn missing_tree_sizes_do_not_force_an_event_for_every_block() {
    let (send, receive) = crossbeam_channel::unbounded();
    let mut reporter = Reporter::new(send, 1);
    let now = Instant::now();
    for i in 1..=1024 { reporter.update(now, i * 65536, 0); }
    assert_eq!(receive.len(), 1);
    assert_eq!(receive.try_recv().unwrap(), Reply::Progress { id: 1, done: 65536, total: 0 });
    reporter.update(now + INTERVAL, 1 << 26, 0);
    reporter.finish(1 << 26);
    assert_eq!(receive.len(), 2);
    assert_eq!(receive.try_iter().last(), Some(Reply::Progress { id: 1, done: 1 << 26, total: 1 << 26 }));
}

#[tokio::test]
async fn empty_tree_and_unknown_length_finish_with_actual_size() {
    for size in [0, 7] {
        let (send, receive) = crossbeam_channel::unbounded();
        let mut reporter = Reporter::new(send, 9);
        let mut transfer = Transfer::new(&mut reporter, None);
        if size > 0 { transfer.copy(&mut &b"content"[..], &mut tokio::io::sink(), None).await.unwrap(); }
        transfer.finish();
        assert_eq!(receive.try_iter().last(), Some(Reply::Progress { id: 9, done: size, total: size }));
    }
}

#[tokio::test]
async fn progress_closures_receive_actual_totals_at_eof() {
    for (size, total) in [(0, None), (7, None), (7, Some(99))] {
        let events = std::sync::Mutex::new(Vec::new());
        let mut callback = |done, total| events.lock().unwrap().push((done, total));
        let mut transfer = Transfer::new(&mut callback, total);
        transfer.copy(&mut &b"content"[..size], &mut tokio::io::sink(), None).await.unwrap();
        assert_eq!(events.lock().unwrap().last().copied(), (size > 0).then_some((7, total.unwrap_or_default())));
        transfer.finish();
        assert_eq!(events.lock().unwrap().last().copied(), Some((size as u64, size as u64)));
    }
}

#[test]
fn default_progress_finishes_with_the_actual_byte_count() {
    #[derive(Default)]
    struct Updates(Vec<(u64, u64)>);

    impl Progress for Updates {
        fn advance(&mut self, done: u64, total: u64) { self.0.push((done, total)); }
    }

    let mut updates = Updates::default();
    updates.finish(0);
    updates.advance(7, 99);
    updates.finish(7);
    assert_eq!(updates.0, [(0, 0), (7, 99), (7, 7)]);
}
