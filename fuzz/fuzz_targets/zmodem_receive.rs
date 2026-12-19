#![no_main]

use aster_zmodem::receive::Receiver;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let [step, stream @ ..] = data else { return };
    let mut receiver = Receiver::new();
    for chunk in stream.chunks(1 + usize::from(*step % 64)) {
        let _ = receiver.feed(chunk);
        if receiver.finished() {
            break;
        }
    }
    let _ = receiver.rest();
});
