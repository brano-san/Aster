use super::*;

#[test]
fn blocks_keep_owned_data_and_stop_on_failure() {
    #[derive(Default)]
    struct Sink(Vec<(usize, usize)>);
    impl Write for Sink {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            self.0.push((data.as_ptr() as usize, data.len()));
            if self.0.len() > 1 { return Err(io::ErrorKind::BrokenPipe.into()); }
            Ok(data.len())
        }
        fn flush(&mut self) -> io::Result<()> { Ok(()) }
    }
    let data = vec![1; DATA_BLOCK * 3 + 1];
    let ptr = data.as_ptr() as usize;
    let mut sink = Sink::default();
    assert!(write_blocks(&mut sink, &data, || false).is_err());
    assert_eq!(sink.0, [(ptr, DATA_BLOCK), (ptr + DATA_BLOCK, DATA_BLOCK)]);
    let mut revoked = Sink::default();
    let stops = std::cell::Cell::new(false);
    write_blocks(&mut revoked, &data, || stops.replace(true)).unwrap();
    assert_eq!(revoked.0.len(), 1);
    for n in [0, 3, 4, 5] { assert_eq!(status(&vec![0; n]).is_ok(), n == 4); }
}

#[test]
fn paused_writer_keeps_resize_inline_in_order() {
    let (tx, rx) = channel();
    let commands = Commands(tx);
    let mut reserved = 0;
    for cols in 0..4096 {
        commands.resize(super::super::RESIZE, cols, 21).unwrap();
    }
    commands.send((KILL, Vec::new())).unwrap();
    for cols in 0u16..4096 {
        let frame = rx.recv().unwrap();
        assert_eq!(frame.kind, super::super::RESIZE);
        assert_eq!(frame.bytes.bytes()[..2], cols.to_le_bytes());
        if let Payload::Data(bytes) = frame.bytes { reserved += bytes.capacity(); }
    }
    assert_eq!(rx.recv().unwrap().kind, KILL);
    eprintln!("MEASURE resize payload={reserved} frame={}", size_of::<ClientFrame>());
    assert_eq!(reserved, 0);
}
