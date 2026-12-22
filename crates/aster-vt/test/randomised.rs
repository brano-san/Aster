use super::*;
use random::Random;

#[path = "grid.rs"]
mod grid;
#[path = "random.rs"]
mod random;

fn terminal(size: Size, scrollback: usize) -> Terminal {
    Terminal::new(size, Options { scrollback, ..Options::default() }, Arc::new(|_| {}))
}

fn random_size(random: &mut Random) -> Size { Size::new(2 + random.below(14), 1 + random.below(9)) }

fn output(random: &mut Random, size: Size) -> String {
    let words = ["a", "ab", "aab", "aaaa", "b ", " ", "ab\r\n", "\r\n", "\r\n", "\n", "\r", "\t", "\x08", "界", "界b", "a界", "é", "e\u{301}", "\u{1f44d}\u{1f3fd}", "\u{200d}"];
    let modes = ["\x1b[?6h", "\x1b[?6l", "\x1b[?7l", "\x1b[?7h", "\x1b[4h", "\x1b[4l", "\x1b[?1049h", "\x1b[?1049l", "\x1b[?1049l", "\x1b[?2026h", "\x1b[?2026l", "\x1b[?2027h", "\x1b[?2027l", "\x1b[r", "\x1b[?7h\x1b[4l"];
    let marks = ["\x1b]133;A\x07", "\x1b]133;B\x07", "\x1b]133;C\x07", "\x1b]133;D;1\x07"];
    let simple = ["\x1b7", "\x1b8", "\x1bM", "\x1bD", "\x1bE", "\x1b#8", "\x1b[41m", "\x1b[m", "\x1b[1m", "\x1bPq~\x1b\\"];
    let [row, col, count] = [size.rows, size.cols, 5].map(|limit| 1 + random.below(limit));
    match random.below(64) {
        0..=35 => (0..1 + random.below(4)).map(|_| *random.pick(&words)).collect(),
        36..=38 => random.pick(&words).repeat(1 + random.below(size.cols * 2)),
        39..=42 => format!("\x1b[{row};{col}H"),
        43..=52 => format!("\x1b[{count}{}", random.pick(&["@", "P", "X", "L", "M", "S", "T", "b", "A", "B", "C", "D", "I", "Z"])),
        53..=55 => format!("\x1b[{}{}", random.below(3), random.pick(&["J", "K"])),
        56 => format!("\x1b[{row};{}r", row + random.below(size.rows)),
        57..=59 => (*random.pick(&modes)).into(),
        60 => (*random.pick(&marks)).into(),
        61 if random.below(8) == 0 => (*random.pick(&["\x1bc", "\x1b[3J", "\x1b[?3h"])).into(),
        _ => (*random.pick(&simple)).into(),
    }
}

fn visible_cells(t: &Terminal) -> Vec<Vec<Cell>> {
    (0..t.size().rows).map(|line| {
        let mut cells = Vec::new();
        t.visible_row(line, |v| {
            let mut cell = v.cell.clone();
            cell.flags.remove(protected_output::PRIVATE | Flags::LEADING_WIDE_CHAR_SPACER);
            if cell.extra.as_deref().is_some_and(|extra| *extra == Default::default()) { cell.extra = None; }
            cells.push(cell);
        });
        cells
    }).collect()
}

#[test]
fn bounded_repeats_show_the_same_screen_as_every_repeat_would() {
    random::rounds(60, |random| {
        let size = random_size(random);
        let setup: String = (0..12).map(|_| output(random, size)).collect::<String>().replace("\x1b[?2026h", "");
        let symbol = *random.pick(&["x", "界", "é", "e\u{301}", "\u{1f3fd}", "\u{1f1e6}", "\u{1112}", "\u{200d}"]);
        let last = symbol.chars().last().unwrap();
        let count = 1 + random.below(size.cols * (size.rows + 9)) + if random.below(3) == 0 { random.below(9000) } else { 0 };
        let start = |scrollback| {
            let mut t = terminal(size, scrollback);
            t.feed(setup.as_bytes());
            t.feed(symbol.as_bytes());
            t
        };
        let mut every = start(300);
        every.feed(last.to_string().repeat(count).as_bytes());
        let mut bounded = start(300);
        let sequence = format!("{}{count}{}", random.pick(&["\x1b[", "\x1b[\0", "\x1b]2;x\x1b[", "\x1bP+x\x1b\x1b["]), random.pick(&["b", ";7b", ":3b", "\0b"]));
        let step = 1 + random.below(sequence.len());
        for chunk in sequence.as_bytes().chunks(step) { bounded.feed(chunk); }
        assert_eq!(bounded.term.grid().cursor, every.term.grid().cursor, "{count} of {symbol:?} after {setup:?}");
        assert!(visible_cells(&bounded) == visible_cells(&every), "{count} of {symbol:?} after {setup:?}\n{}\n{}", bounded.debug_dump(), every.debug_dump());
        grid::check(&mut bounded);
    });
}

#[test]
fn a_flood_of_repeats_does_bounded_work_and_releases_the_terminal_between_batches() {
    let size = Size::new(120, 40);
    let flood = format!("x{}", "\x1b[65535b".repeat(1000));
    let limit = command_handler::repeat_limit(size.cols, size.rows) + size.cols;
    for prefix in ["", "\x1b[?2026h"] {
        let mut t = terminal(size, 100);
        command_handler::INPUTS.set(0);
        t.feed(format!("{prefix}{flood}").as_bytes());
        t.finish_sync();
        let inputs = command_handler::INPUTS.get();
        assert!((1000 * size.cols * size.rows..=1 + 1000 * limit).contains(&inputs), "{inputs}");
    }
    let mut rest = flood.as_bytes();
    let mut batches = 0;
    while !rest.is_empty() {
        let end = osc::repeat_batch(rest, size, false);
        let mut t = terminal(size, 100);
        command_handler::INPUTS.set(0);
        t.feed(&rest[..end]);
        assert!(command_handler::INPUTS.get() <= 64 * 1024 + 2 * limit);
        rest = &rest[end..];
        batches += 1;
    }
    assert!(batches > 50, "{batches}");
    let shared = FairMutex::new(terminal(size, 100));
    Terminal::feed_shared(&shared, flood.as_bytes(), |_, _| {});
    assert_eq!(shared.lock().output_seq(), batches);
    assert_eq!(osc::repeat_batch("\x1b[65535b".repeat(9).as_bytes(), size, true), 16);
    let plain = "plain text 65535b \x1b[1;31mred\x1b[m\r\n".repeat(200);
    assert_eq!(osc::repeat_batch(plain.as_bytes(), size, false), plain.len());
}
