use super::*;
use aster_proto::transfer_write::MAX_BLOCKS;

#[test]
fn slow_transport_starts_deadline_after_last_write() {
    let mut controller = super::super::Transfer::new(Default::default());
    let offer = aster_zmodem::frame::hex_header(aster_zmodem::frame::Header::at(aster_zmodem::frame::ZRINIT, 0));
    controller.input(&offer);
    controller.send_files(&["Cargo.toml".into()]);
    let mut window = WriteWindow::default();
    let mut blocks = Outcome { write: vec![vec![1; 16 * 1024]; MAX_BLOCKS + 1], ..Default::default() };
    let queued = controller.writes.stage(&mut blocks, true).unwrap();
    let now = Instant::now();
    let mut receipts = Vec::new();
    for _ in 0..MAX_BLOCKS { receipts.push(controller.writes.reserve(&mut window).unwrap().1); }
    assert_eq!(controller.writes.reserve(&mut window).unwrap_err(), ErrorKind::WouldBlock);
    assert!(controller.expire(now + Duration::from_secs(33)).is_none());
    assert_eq!(queued.try_recv(), Err(crossbeam_channel::TryRecvError::Empty));
    receipts.remove(0).complete(Ok(()));
    assert!(controller.writes.complete(window.try_recv().unwrap()).unwrap().is_none());
    receipts.push(controller.writes.reserve(&mut window).unwrap().1);
    controller.writes.submitted();
    assert!(queued.recv().is_err());
    let mut completed = None;
    for receipt in receipts.into_iter().rev() {
        receipt.complete(Ok(()));
        let mut done = window.try_recv().unwrap();
        done.outcome = Ok(now + Duration::from_secs(33 * done.sequence));
        completed = controller.writes.complete(done).unwrap();
    }
    let sent = now + Duration::from_secs(33 * (MAX_BLOCKS + 1) as u64);
    assert_eq!(completed, Some(sent));
    controller.control_written(completed.unwrap());
    assert!(controller.expire(sent + Duration::from_secs(14)).is_none());
    assert_eq!(controller.expire(sent + Duration::from_secs(15)).unwrap().note, Some(super::super::Note::Ended));
}

#[test]
fn every_written_block_gives_the_rest_of_the_upload_a_new_deadline() {
    let mut writes = Writes::default();
    let mut window = WriteWindow::default();
    writes.start();
    writes.stage(&mut Outcome { write: vec![vec![1]; 3], ..Default::default() }, false);
    let first = writes.deadline().unwrap();
    let mut write = |sent: Instant| {
        writes.reserve(&mut window).unwrap().1.complete(Ok(()));
        let mut done = window.try_recv().unwrap();
        done.outcome = Ok(sent);
        (writes.complete(done).unwrap(), writes.deadline())
    };
    for minutes in 1..=2 {
        let sent = first + Duration::from_secs(60 * minutes);
        assert_eq!(write(sent), (None, Some(sent + WRITE_IDLE)));
    }
    let last = first + Duration::from_secs(180);
    assert_eq!(write(last), (Some(last), None));
}

#[test]
fn stale_completion_cannot_confirm_a_later_transfer() {
    let mut writes = Writes::default();
    let mut window = WriteWindow::default();
    writes.start();
    writes.stage(&mut Outcome { write: vec![vec![1]], ..Default::default() }, false);
    let old = writes.reserve(&mut window).unwrap().1;
    writes.cancel();
    assert!(old.cancelled());
    writes.start();
    writes.stage(&mut Outcome { write: vec![vec![2]], ..Default::default() }, false);
    let new = writes.reserve(&mut window).unwrap().1;
    let deadline = writes.deadline().unwrap();
    old.complete(Err(ErrorKind::Interrupted));
    assert!(writes.complete(window.try_recv().unwrap()).unwrap().is_none());
    assert_eq!(writes.deadline(), Some(deadline));
    new.complete(Err(ErrorKind::BrokenPipe));
    assert_eq!(writes.complete(window.try_recv().unwrap()), Err(ErrorKind::BrokenPipe));
}

#[test]
fn stalled_write_cancels_the_driver_and_releases_the_reader() {
    use aster_zmodem::frame::{abort_sequence, hex_header, Header, ZRQINIT};
    let mut controller = super::super::Transfer::new(Default::default());
    controller.input(&hex_header(Header::at(ZRQINIT, 0)));
    let mut output = controller.accept();
    let mut window = WriteWindow::default();
    let reader = controller.writes.stage(&mut output, true).unwrap();
    let receipt = controller.writes.reserve(&mut window).unwrap().1;
    let deadline = controller.receive_deadline().unwrap();
    assert!(controller.expire(deadline - Duration::from_millis(1)).is_none());
    assert_eq!(controller.expire(deadline).unwrap().write, [abort_sequence()]);
    assert!(receipt.cancelled());
    assert_eq!(reader.try_recv(), Err(crossbeam_channel::TryRecvError::Disconnected));
    assert!(!controller.active());
}
