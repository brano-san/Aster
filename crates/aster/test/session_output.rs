use super::*;
use crossbeam_channel::{bounded, unbounded, TryRecvError};

#[test]
fn drain_signal_waits_for_the_last_partial_read_and_eof() {
    let (tx, rx) = unbounded();
    let (drained, finished) = bounded(0);
    let mut output = Output::new(rx, Some(drained));
    tx.send(Vec::new()).unwrap();
    tx.send(b"abc".to_vec()).unwrap();
    drop(tx);
    let mut part = [0; 2];
    output.read_exact(&mut part).unwrap();
    assert_eq!(&part, b"ab");
    assert_eq!(finished.try_recv(), Err(TryRecvError::Empty));
    assert_eq!(output.read(&mut part).unwrap(), 1);
    assert_eq!(part[0], b'c');
    assert_eq!(output.read(&mut part).unwrap(), 0);
    assert_eq!(finished.try_recv(), Err(TryRecvError::Disconnected));
}

#[test]
fn zero_length_reads_do_not_consume_or_wait_for_messages() {
    let (tx, rx) = bounded(1);
    let mut reader = Output::new(rx, None);
    tx.send(vec![42]).unwrap();
    assert_eq!(reader.read(&mut []).unwrap(), 0);
    assert!(tx.is_full());
    let mut out = [0];
    reader.read_exact(&mut out).unwrap();
    assert_eq!(out, [42]);
}

#[test]
fn echo_and_device_data_keep_ticket_order_across_wrap_and_eof() {
    let display = std::sync::Arc::new(Display::default());
    let (drained, finished) = bounded(0);
    let mut reader = display.reader(drained);
    assert_eq!(reader.read(&mut []).unwrap(), 0);
    let first = display.stage(vec![1; DISPLAY_LIMIT + 3]);
    let second = display.stage(vec![2; 7]);
    display.finish();
    assert!(!display.stage(vec![3])());
    std::thread::scope(|scope| {
        let later = scope.spawn(second);
        let earlier = scope.spawn(first);
        let peak = display.wait_full();
        let mut output = Vec::new();
        reader.read_to_end(&mut output).unwrap();
        assert!(earlier.join().unwrap());
        assert!(later.join().unwrap());
        assert_eq!(peak, DISPLAY_LIMIT);
        assert_eq!(output.len(), DISPLAY_LIMIT + 10);
        assert!(output[..DISPLAY_LIMIT + 3].iter().all(|&b| b == 1));
        assert_eq!(&output[DISPLAY_LIMIT + 3..], &[2; 7]);
        assert_eq!(finished.try_recv(), Err(TryRecvError::Disconnected));
    });
}

#[test]
fn dropping_reader_releases_both_waiting_producers() {
    let display = std::sync::Arc::new(Display::default());
    let reader = display.reader(bounded(0).0);
    let first = display.stage(vec![1; DISPLAY_LIMIT + 1]);
    let second = display.stage(vec![2; 7]);
    std::thread::scope(|scope| {
        let earlier = scope.spawn(first);
        let later = scope.spawn(second);
        assert_eq!(display.wait_full(), DISPLAY_LIMIT);
        drop(reader);
        assert!(!earlier.join().unwrap());
        assert!(!later.join().unwrap());
    });
}

#[test]
fn display_releases_peak_storage_between_bursts() {
    let display = std::sync::Arc::new(Display::default());
    let mut reader = display.reader(crossbeam_channel::bounded(0).0);
    let mut block = vec![0; DISPLAY_LIMIT];
    let mut capacities = Vec::new();
    let mut growths = 0;
    for cycle in [1, 2] {
        let before = display.state.lock().unwrap().bytes.capacity();
        assert!(display.stage(vec![cycle; DISPLAY_LIMIT])());
        let peak = display.state.lock().unwrap().bytes.capacity();
        growths += usize::from(peak > before);
        reader.read_exact(&mut block).unwrap();
        assert!(block.iter().all(|&b| b == cycle));
        capacities.push((peak, display.state.lock().unwrap().bytes.capacity()));
    }
    eprintln!("display capacities={capacities:?} growths={growths}");
    assert_eq!(growths, 2);
    assert!(capacities.iter().all(|&(peak, idle)| peak >= DISPLAY_LIMIT && idle <= 131072));
    display.finish();
    assert_eq!(reader.read(&mut block).unwrap(), 0);
}

#[test]
fn queued_small_output_coalesces() {
    let (tx, rx) = unbounded();
    let mut output = Output::new(rx, None);
    let expected: Vec<u8> = "λ🦀\x1b[34m".as_bytes().iter().copied().cycle().take(2048).collect();
    for bytes in expected.chunks(32) { tx.send(bytes.to_vec()).unwrap(); }
    drop(tx);
    let mut data = Vec::new();
    let mut buf = Vec::new();
    let mut reads = 0;
    loop {
        let n = read_block(&mut output, &mut buf).unwrap();
        if n == 0 { break; }
        data.extend_from_slice(&buf[..n]);
        reads += 1;
    }
    assert_eq!(data, expected);
    eprintln!("queued_from=network messages=64 bytes={} deliveries={reads}", data.len());
    assert_eq!(reads, 1);
}

#[test]
fn owned_output_chunks() {
    let mut total = 0;
    for size in [32768, 512] {
        let (tx, rx) = bounded(1);
        let mut reader = Output::new(rx, None);
        let mut buffer = vec![0; 64 << 10];
        let mut copied = 0;
        for _ in 0..(64 << 20) / size {
            let bytes = vec![7; size];
            let original = bytes.as_ptr();
            tx.send(bytes).unwrap();
            let n = read_block(&mut reader, &mut buffer).unwrap();
            assert_eq!(n, size);
            if buffer.as_ptr() != original { copied += n; }
        }
        drop(tx);
        assert_eq!(read_block(&mut reader, &mut buffer).unwrap(), 0);
        eprintln!("network_chunk={size} total_bytes=67108864 copied_bytes={copied} idle_bytes={}", buffer.capacity() * std::mem::size_of::<u8>());
        total += copied;
    }
    assert_eq!(total, 0);
}

#[test]
fn display_capacity_irregular() {
    let mut peak = 0;
    for size in [6000, 8191] {
        let display = Display::default();
        let data = vec![3; size];
        for step in 0..DISPLAY_LIMIT / size {
            if step % 2 == 0 { display.try_append(&data).unwrap(); }
            else { assert!(display.stage(data.clone())()); }
        }
        let mut pending = display.state.lock().unwrap();
        let bytes = pending.bytes.capacity() * size_of::<u8>();
        eprintln!("display_chunk={size} capacity_bytes={bytes}");
        peak = peak.max(bytes);
        assert!(pending.bytes.drain(..).all(|b| b == 3));
    }
    assert!(peak <= DISPLAY_LIMIT);
}

#[test]
fn ssh_releases_every_dequeued_chunk_once_even_when_batched() {
    let (tx, rx) = crossbeam_channel::bounded(64);
    for _ in 0..64 { tx.send(vec![1, 2]).unwrap(); }
    drop(tx);
    let mut output = Output::ssh(rx, Default::default());
    let mut byte = [0];
    output.read_exact(&mut byte).unwrap();
    output.read_exact(&mut byte).unwrap();
    assert_eq!(*output.queue.notifications.get_mut(), 1);
    let mut buffer = Vec::new();
    assert_eq!(read_block(&mut output, &mut buffer).unwrap(), 126);
    assert_eq!(read_block(&mut output, &mut buffer).unwrap(), 0);
    assert_eq!(*output.queue.notifications.get_mut(), 64);
}
