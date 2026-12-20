#![no_main]

use aster_ssh::socks::{Handshake, Step};
use libfuzzer_sys::fuzz_target;

fn parse(data: &[u8], width: usize) -> (Vec<Step>, Vec<u8>) {
    let mut handshake = Handshake::new();
    let mut steps = Vec::new();
    for chunk in data.chunks(width) {
        steps.extend(handshake.feed(chunk).into_iter().filter(|s| *s != Step::More));
        if matches!(steps.last(), Some(Step::Fail(_))) { break; }
    }
    let rest = handshake.rest();
    assert!(handshake.rest().is_empty());
    if matches!(steps.last(), Some(Step::Connect { .. })) {
        assert!(data.ends_with(&rest));
        assert!((1..=1024).contains(&(data.len() - rest.len())));
    } else {
        assert!(rest.is_empty());
    }
    (steps, rest)
}

fuzz_target!(|data: &[u8]| {
    let data = &data[..data.len().min(4096)];
    let whole = parse(data, data.len().max(1));
    assert_eq!(parse(data, 1 + data.len() % 17), whole);
    let mut valid = b"\x05\x01\x00\x05\x01\x00\x03\x03abc\x01\xbb".to_vec();
    valid.extend_from_slice(data);
    let (steps, tail) = parse(&valid, 1 + data.len() % 23);
    assert!(matches!(steps.last(), Some(Step::Connect { host, port: 443 }) if host == "abc"));
    assert_eq!(tail, data);
});
