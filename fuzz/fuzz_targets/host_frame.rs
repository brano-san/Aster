#![no_main]

use aster_platform::host::{read_frame, write_frame};
use libfuzzer_sys::fuzz_target;
use std::io::{self, Read};

struct Chunks<'a> {
    bytes: &'a [u8],
    width: usize,
}

impl Read for Chunks<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.width.min(buf.len());
        self.bytes.read(&mut buf[..n])
    }
}

fuzz_target!(|data: &[u8]| {
    const LIMIT: usize = 64 * 1024;
    let data = &data[..data.len().min(LIMIT)];
    let width = 1 + data.len() % 17;
    if data.len() < 5 || u32::from_le_bytes(data[1..5].try_into().unwrap()) <= LIMIT as u32 + 1 {
        let mut whole = data;
        let mut chunks = Chunks { bytes: data, width };
        let frame = read_frame(&mut whole).map_err(|e| e.kind());
        assert_eq!(read_frame(&mut chunks).map_err(|e| e.kind()), frame);
        assert_eq!(chunks.bytes, whole);
        if let Ok(Some((kind, body))) = frame {
            let mut encoded = Vec::new();
            write_frame(&mut encoded, kind, &body).unwrap();
            assert_eq!(encoded, &data[..data.len() - whole.len()]);
        }
    }
    let Some((&kind, body)) = data.split_first() else { return };
    let mut encoded = Vec::new();
    write_frame(&mut encoded, kind, body).unwrap();
    encoded.extend_from_slice(data);
    let mut chunks = Chunks { bytes: &encoded, width };
    let (found, payload) = read_frame(&mut chunks).unwrap().unwrap();
    assert_eq!(found, kind);
    assert_eq!(payload, body);
    assert_eq!(chunks.bytes, data);
});
