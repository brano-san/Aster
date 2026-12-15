use crate::runner::{Bench, Scale, Work};
use aster_proto::input::{Backspace, InputMode};
use aster_proto::newline::Newlines;
use aster_proto::stream::{Incoming, Outgoing, StreamOptions};
use aster_proto::telnet::Telnet;
use std::hint::black_box;

pub fn benchmarks() -> Vec<Bench> {
    vec![
        Bench::new("proto/incoming", |s| incoming(s, false, 8192)),
        Bench::new("proto/outgoing", outgoing),
        Bench::new("proto/outgoing_plain", |s| paste(s, InputMode::Normal, false)),
        Bench::new("proto/readline_append", |s| paste(s, InputMode::Readline, false)),
        Bench::new("proto/readline_tabs", |s| paste(s, InputMode::Readline, true)),
        Bench::new("proto/readline_device", device),
        Bench::new("proto/telnet_receive", telnet),
        Bench::new("proto/telnet_owned_ascii", |s| {
            let count = s.pick(256, 2);
            let block = vec![b'x'; 16384];
            Work::prepared(Vec::new(), move |packets| {
                packets.resize(count, block.clone());
            }, |packets| {
                let mut enter = aster_proto::newline::NewlineConverter::new(Newlines::CrLf);
                for packet in packets.drain(..) {
                    let bytes = enter.convert_owned(black_box(packet));
                    black_box(Telnet::escape_owned(bytes));
                }
            }).throughput(count * 16384)
        }),
        Bench::new("proto/telnet_escape", |s| {
            let bytes = binary(s);
            let len = bytes.len();
            Work::new(move || Telnet::escape_outgoing(black_box(&bytes))).throughput(len)
        }),
        Bench::new("proto/hex_view", |s| incoming(s, true, 8192)),
        Bench::new("proto/hex_view_1k", |s| incoming(s, true, 1024)),
        Bench::new("proto/hex_format", |s| {
            let bytes = binary(s);
            let len = bytes.len();
            Work::new(move || {
                let mut dump = aster_proto::hex::HexDump::new();
                for packet in black_box(&bytes).chunks(8192) { black_box(dump.format(packet)); }
            }).throughput(len)
        }),
    ]
}

pub fn binary(scale: Scale) -> Vec<u8> {
    (0..=255).cycle().take(scale.pick(4 * 1024 * 1024, 2048)).collect()
}

fn repeated(scale: Scale, block: &[u8]) -> Vec<u8> {
    block.repeat(scale.pick(4 * 1024 * 1024, 1024).div_ceil(block.len()))
}

fn incoming(scale: Scale, hex: bool, packet_size: usize) -> Work {
    let (bytes, options) = if hex {
        (binary(scale), StreamOptions { hex_output: true, ..Default::default() })
    } else {
        (repeated(scale, b"000123: response from endpoint\r\nnext record\n"), StreamOptions { timestamps: true, newlines_in: Newlines::CrLf, ..Default::default() })
    };
    let len = bytes.len();
    Work::new(move || {
        let (mut stream, error) = Incoming::new(&options);
        assert!(error.is_none());
        for packet in black_box(&bytes).chunks(packet_size) {
            black_box(stream.feed_timed(packet, || [12, 34, 56, 789]));
        }
    }).throughput(len)
}

fn outgoing(scale: Scale) -> Work {
    let data = repeated(scale, b"set port 100x\x7f1\r\nstatus\n");
    let len = data.len();
    let options = StreamOptions { input: InputMode::LocalEcho, newlines_out: Newlines::CrLf, backspace: Backspace::CtrlH, ..Default::default() };
    Work::new(move || {
        let mut stream = Outgoing::new(&options);
        for packet in black_box(&data).chunks(8192) { black_box(stream.feed(packet)); }
    }).throughput(len)
}

fn telnet(scale: Scale) -> Work {
    let mut block = b"\xff\xfb\x01\xff\xfd\x1f\xff\xfd\x18\xff\xfa\x18\x01\xff\xf0".to_vec();
    block.extend(b"data\xff\xff more data\r\n".repeat(32));
    block.extend(b"\xff\xfc\x01\xff\xfe\x1f");
    let data = repeated(scale, &block);
    let len = data.len();
    Work::new(move || {
        let mut parser = Telnet::new("aster", 120, 40);
        for packet in black_box(&data).chunks(8192) { black_box(parser.receive(packet)); }
    }).throughput(len)
}

fn device(scale: Scale) -> Work {
    let len = scale.pick(8 * 1024 * 1024, 1024);
    let mut stream = Outgoing::new(&StreamOptions { input: InputMode::Readline, ..Default::default() });
    for chunk in vec![b'x'; len].chunks(16384) { stream.feed(chunk); }
    stream.feed(b"\x1b[D");
    let mut buffer = vec![0; 65536];
    Work::new(move || {
        let echo = stream.device_echo(vec![b'x'], |_| 1);
        let mut bytes = 0;
        let size = buffer.len();
        for chunk in echo.segments().flat_map(|part| part.chunks(size)) {
            buffer[..chunk.len()].copy_from_slice(chunk);
            black_box(&buffer[..chunk.len()]);
            bytes += chunk.len();
        }
        assert!(bytes >= len * 2);
    })
}

fn paste(scale: Scale, input: InputMode, tabs: bool) -> Work {
    let line = input == InputMode::Readline;
    let len = scale.pick(if line { 2 } else { 8 } * 1024 * 1024, 1024);
    let mut bytes = vec![b'x'; len];
    let mut submitted = len + 1;
    if tabs {
        for packet in bytes.chunks_mut(16384) {
            packet[packet.len() / 2] = b'\t';
            submitted -= 1;
        }
    }
    let options = StreamOptions { input, timestamps: true, ..Default::default() };
    Work::new(move || {
        let mut stream = Outgoing::new(&options);
        for packet in black_box(&bytes).chunks(if line { 16384 } else { 4096 }) {
            black_box(stream.feed(packet));
        }
        if line { assert_eq!(stream.feed(b"\r").send.len(), submitted); }
    }).throughput(len)
}
