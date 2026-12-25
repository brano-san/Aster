use super::*;

#[test]
fn replay_delay_allows_small_blocks_and_preserves_order() {
    let (writer, reader) = subscribe();
    for index in 0..65 {
        assert!(writer.push(&Arc::from(vec![index; 1024])));
    }
    let mut sender = Some(writer);
    let mut bytes = Vec::new();
    assert!(reader.drain(|block| {
        if let Some(writer) = sender.take() {
            assert!(writer.push(&Arc::from(vec![65; 1024])));
        }
        bytes.extend_from_slice(block);
        Ok(())
    }).unwrap());
    assert_eq!(bytes.len(), 66 * 1024);
    for (index, block) in bytes.as_chunks::<1024>().0.iter().enumerate() {
        assert!(block.iter().all(|b| *b == index as u8));
    }
}

#[test]
fn overflow_is_distinct_from_exit_and_stays_local_to_one_client() {
    let (slow, delayed) = subscribe();
    let (fast, live) = subscribe();
    let bytes = Arc::from(vec![42; CHUNK]);
    for _ in 0..LIMIT / CHUNK { assert!(slow.push(&bytes)); }
    assert!(!slow.push(&Arc::from([1])));
    assert!(fast.push(&bytes));
    drop(slow);
    drop(fast);
    let mut count = 0;
    assert!(!delayed.drain(|b| { count += b.len(); Ok(()) }).unwrap());
    assert_eq!(count, LIMIT);
    let mut received = Vec::new();
    assert!(live.drain(|b| { received.extend_from_slice(b); Ok(()) }).unwrap());
    assert_eq!(received, &*bytes);
    let (writer, reader) = subscribe();
    drop(reader);
    assert!(!writer.push(&bytes));
}

#[test]
fn spill_releases_peak_storage_between_bursts() {
    let (writer, reader) = subscribe();
    let mut tx = Some(writer);
    let mut growths = 0;
    let mut capacities = Vec::new();
    let mut fill = |sender: &Publisher, value| {
        let mut previous = reader.0.state.lock().unwrap().spill.capacity();
        for size in std::iter::repeat_n(1024, 64).chain(std::iter::repeat_n(CHUNK, 63)) {
            assert!(sender.push(&Arc::from(vec![value; size])));
            let capacity = reader.0.state.lock().unwrap().spill.capacity();
            growths += usize::from(capacity > previous);
            previous = capacity;
        }
    };
    fill(tx.as_ref().unwrap(), 1);
    let mut total = 0;
    let mut peak = reader.0.state.lock().unwrap().spill.capacity();
    assert!(reader.drain(|block| {
        assert!(block.iter().all(|&byte| byte == if total < LIMIT { 1 } else { 2 }));
        total += block.len();
        if total.is_multiple_of(LIMIT) {
            capacities.push((peak, reader.0.state.lock().unwrap().spill.capacity()));
            if total == LIMIT {
                fill(tx.as_ref().unwrap(), 2);
                peak = reader.0.state.lock().unwrap().spill.capacity();
            } else { tx.take(); }
        }
        Ok(())
    }).unwrap());
    eprintln!("spill capacities={capacities:?} growths={growths}");
    assert_eq!(total, LIMIT * 2);
    assert!(capacities.iter().all(|&(peak, idle)| peak >= LIMIT - CHUNK && idle <= CHUNK * 2));
}

fn lagging() -> (Publisher, Subscriber, std::sync::mpsc::Receiver<()>) {
    let (writer, reader) = subscribe();
    let (revoked, aborted) = std::sync::mpsc::channel();
    writer.control(Box::new(move || revoked.send(()).unwrap()));
    let bytes = Arc::from(vec![7; CHUNK]);
    while writer.lag().is_none() { assert!(writer.push(&bytes)); }
    (writer, reader, aborted)
}

#[test]
fn a_client_that_stops_reading_is_revoked_after_the_stall_limit() {
    let (writer, reader, aborted) = lagging();
    writer.lag().unwrap().wait(3, || false);
    aborted.try_recv().unwrap();
    assert!(!writer.push(&Arc::from([1])));
    drop(writer);
    assert!(!reader.drain(|_| Ok(())).unwrap());
}

#[test]
fn pacing_ends_on_progress_detach_and_cancellation() {
    let (writer, reader, aborted) = lagging();
    writer.lag().unwrap().wait(u32::MAX, || true);
    let lag = writer.lag().unwrap();
    let waiting = std::thread::spawn(move || lag.wait(u32::MAX, || false));
    let bytes: Arc<[u8]> = Arc::from(vec![7; CHUNK]);
    let mut writer = Some(writer);
    let mut paced = 0;
    reader.drain(|_| {
        paced += 1;
        if paced == 2 {
            let writer = writer.take().unwrap();
            while writer.lag().is_none() { assert!(writer.push(&bytes)); }
            let lag = writer.lag().unwrap();
            let detached = std::thread::spawn(move || lag.wait(u32::MAX, || false));
            drop(writer);
            detached.join().unwrap();
        }
        Ok(())
    }).unwrap();
    waiting.join().unwrap();
    let (writer, reader, _aborted) = lagging();
    let lag = writer.lag().unwrap();
    drop(reader);
    lag.wait(u32::MAX, || false);
    assert!(aborted.try_recv().is_err());
}
