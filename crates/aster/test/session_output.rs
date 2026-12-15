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
