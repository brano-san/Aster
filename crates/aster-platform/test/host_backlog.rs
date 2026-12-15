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
    for (index, block) in bytes.chunks_exact(1024).enumerate() {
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
