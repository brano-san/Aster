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
