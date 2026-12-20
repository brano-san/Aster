#![no_main]

use aster_vt::{Flags, Options, Size, Terminal};
use libfuzzer_sys::fuzz_target;
use std::sync::Arc;

#[path = "../../crates/aster-vt/test/grid.rs"]
mod grid;

fn size(a: u8, b: u8) -> Size {
    Size::new(2 + usize::from(a % 90), 1 + usize::from(b % 40))
}

fuzz_target!(|data: &[u8]| {
    let [a, b, step, stream @ ..] = data else { return };
    let stream = &stream[..stream.len().min(64 * 1024)];
    let mut terminals = [0, 1].map(|_| {
        let options = Options { scrollback: 300, ..Options::default() };
        let mut terminal = Terminal::new(size(*a, *b), options, Arc::new(|_| {}));
        terminal.configure_images(true, 4);
        terminal
    });
    let step = 1 + usize::from(*step % 128);
    let mut start = 0;
    for (index, chunk) in stream.chunks(step).take(7 * 10).enumerate() {
        let action = (index % 7, chunk[0] % 4);
        if !matches!(action, (3, 0) | (5, 1) | (6, 2)) { continue; }
        let end = index * step + chunk.len();
        feed(&mut terminals, &stream[start..end], step);
        start = end;
        for terminal in &mut terminals {
            if action == (3, 0) {
                terminal.resize(size(chunk[0], chunk[chunk.len() - 1]));
            } else {
                terminal.clear_display(action == (5, 1));
            }
            grid::check(terminal);
        }
    }
    feed(&mut terminals, &stream[start..], step);
    for terminal in &terminals { grid::check(terminal); }
    let [a, b] = terminals;
    assert_eq!(a.history(), b.history());
    assert_eq!(a.cursor(), b.cursor());
    assert_eq!(a.screen_text(), b.screen_text());
});

fn feed([split, whole]: &mut [Terminal; 2], data: &[u8], step: usize) {
    if data.is_empty() { return; }
    for chunk in data.chunks(step) { split.feed_replay(chunk); }
    whole.feed_replay(data);
}
