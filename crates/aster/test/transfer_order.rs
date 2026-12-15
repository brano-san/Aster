use super::*;
use crate::zmodem::Note;
use std::path::PathBuf;
use aster_zmodem::frame::{hex_header, Header, ZRQINIT};

#[test]
fn cancel_follows_accept_delivery_and_next_offer_can_start() {
    let transfers = Transfers::new(Transfer::new(PathBuf::new()));
    let mut accepting = transfers.turn();
    let header = hex_header(Header::new(ZRQINIT, [0; 4]));
    assert_eq!(accepting.input(&header).note, Some(Note::Incoming));
    let accepted = accepting.accept();
    let (events, order) = bounded(3);
    std::thread::scope(|scope| {
        let (started, ready) = bounded(0);
        let incoming = &transfers;
        let output = events.clone();
        let next = &header;
        scope.spawn(move || {
            started.send(()).unwrap();
            let mut reader = incoming.turn();
            output.send(reader.input(&[0x18; 8]).note).unwrap();
            output.send(reader.input(next).note).unwrap();
        });
        ready.recv().unwrap();
        assert!(transfers.occupied());
        events.send(accepted.note).unwrap();
        drop(accepting);
    });
    assert_eq!(order.try_iter().collect::<Vec<_>>(), [Some(Note::Running), Some(Note::Ended), Some(Note::Incoming)]);
}
