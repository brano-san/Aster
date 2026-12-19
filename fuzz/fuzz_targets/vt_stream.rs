#![no_main]

use aster_vt::{Options, Size, Terminal};
use libfuzzer_sys::fuzz_target;
use std::sync::Arc;

fn size(a: u8, b: u8) -> Size {
    Size::new(2 + usize::from(a % 90), 1 + usize::from(b % 40))
}

fuzz_target!(|data: &[u8]| {
    let [a, b, step, stream @ ..] = data else { return };
    let options = Options { scrollback: 300, ..Options::default() };
    let mut terminal = Terminal::new(size(*a, *b), options, Arc::new(|_| {}));
    terminal.configure_images(true, 4);
    let step = 1 + usize::from(*step % 128);
    for (index, chunk) in stream.chunks(step).enumerate() {
        terminal.feed(chunk);
        match (index % 7, chunk[0] % 4) {
            (3, 0) => terminal.resize(size(chunk[0], chunk[chunk.len() - 1])),
            (5, 1) => terminal.clear_display(true),
            (6, 2) => terminal.clear_display(false),
            _ => {}
        }
    }
    let _ = terminal.screen_text();
    let _ = terminal.history();
});
