use crate::proto::binary;
use crate::runner::{Bench, Scale, Work};
use aster_zmodem::crc::{crc16, crc32};
use aster_zmodem::frame::{bin_header, hex_header, subpacket, Decoder, Header, Item, ZCRCE, ZCRCG, ZDATA, ZEOF, ZRQINIT};
use aster_zmodem::receive::{Receiver, RxEvent};
use aster_zmodem::send::{SendFile, Sender};
use std::hint::black_box;

pub fn benchmarks() -> Vec<Bench> {
    vec![
        Bench::new("zmodem/crc16", |s| buffer(s, crc16)),
        Bench::new("zmodem/crc32", |s| buffer(s, crc32)),
        Bench::new("zmodem/frame_encode", |s| buffer(s, encode)),
        Bench::new("zmodem/frame_decode", decode),
        Bench::new("zmodem/transfer", transfer),
    ]
}

fn buffer<T: 'static>(scale: Scale, process: fn(&[u8]) -> T) -> Work {
    let bytes = binary(scale);
    let len = bytes.len();
    Work::new(move || process(black_box(&bytes))).throughput(len)
}

fn encode(data: &[u8]) -> Vec<u8> {
    let mut wire = bin_header(Header::at(ZDATA, 0), true);
    let mut chunks = data.chunks(1024);
    while let Some(block) = chunks.next() {
        let marker = if chunks.len() == 0 { ZCRCE } else { ZCRCG };
        wire.extend(subpacket(block, marker, true));
    }
    wire.extend(bin_header(Header::at(ZEOF, data.len() as u32), true));
    wire
}

fn decode(scale: Scale) -> Work {
    let data = binary(scale);
    let len = data.len();
    let wire = encode(&data);
    Work::new(move || {
        let mut decoder = Decoder::new();
        let mut offset = 0;
        for chunk in black_box(&wire).chunks(4096) {
            for item in decoder.feed(chunk) {
                match item {
                    Item::Header(h) => { black_box(h); }
                    Item::Subpacket { data: block, .. } => {
                        assert_eq!(block, data[offset..offset + block.len()]);
                        offset += block.len();
                    }
                    _ => panic!("invalid frame"),
                }
            }
        }
        assert_eq!(offset, len);
    }).throughput(len)
}

fn transfer(scale: Scale) -> Work {
    let data = binary(scale);
    let len = data.len();
    Work::prepared((data, None), |(bytes, sender)| {
        let file = SendFile { name: "payload.bin".into(), modified: 0, source: Box::new(bytes.clone()) };
        *sender = Some(Sender::new(vec![file]));
    }, |(bytes, sender)| {
        let mut tx = sender.take().unwrap();
        let mut rx = Receiver::new();
        let mut offset = 0;
        let mut wire = hex_header(Header::new(ZRQINIT, [0; 4]));
        let mut replies = Vec::new();
        for _ in 0..32 {
            for part in wire.chunks(4096) {
                for event in rx.feed(part) {
                    match event {
                        RxEvent::Send(reply) => replies.extend(reply),
                        RxEvent::Data(block) => {
                            assert_eq!(block, bytes[offset..offset + block.len()]);
                            offset += block.len();
                        }
                        RxEvent::Aborted => panic!("transfer aborted"),
                        _ => {}
                    }
                }
            }
            black_box(tx.feed(&replies));
            replies.clear();
            wire.clear();
            while let Some(packet) = tx.poll() { wire.extend(packet); }
            if tx.finished() && rx.finished() {
                assert_eq!(offset, bytes.len());
                return;
            }
        }
        panic!("incomplete transfer");
    }).throughput(len)
}
