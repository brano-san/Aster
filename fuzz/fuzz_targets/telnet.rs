#![no_main]

use aster_proto::telnet::Telnet;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let [step, stream @ ..] = data else { return };
    let mut telnet = Telnet::new("xterm-256color", 80, 24);
    for chunk in stream.chunks(1 + usize::from(*step % 64)) {
        let _ = telnet.receive(chunk);
    }
    let _ = telnet.resize(120, 40);
    let _ = Telnet::escape_outgoing(stream);
});
