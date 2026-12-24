use super::*;
use random::Random;
use tests::grid;
use search::{Search, SearchOptions, VisibleMatch};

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

fn select(random: &mut Random, t: &mut Terminal) {
    let size = t.size();
    let kind = *random.pick(&[SelectionType::Simple, SelectionType::Block, SelectionType::Block, SelectionType::Semantic, SelectionType::Lines]);
    let column = random.below(size.cols + 3);
    let columns = [column, if random.below(2) == 0 { column } else { random.below(size.cols) }];
    let mut ends = columns.map(|column| (t.viewport_point(random.below(size.rows), column), *random.pick(&[Side::Left, Side::Right])));
    if random.below(2) == 0 { ends.reverse(); }
    t.start_selection(kind, ends[0].0, ends[0].1);
    t.update_selection(ends[1].0, ends[1].1);
}

#[test]
fn every_selection_reads_the_cells_it_highlights() {
    random::rounds(120, |random| {
        let mut t = terminal(random_size(random), *random.pick(&[0, 4, 300]));
        for _ in 0..40 {
            t.feed(output(random, t.size()).as_bytes());
            select(random, &mut t);
            if random.below(6) == 0 { disturb(random, &mut t, true); }
            let mut cells = 0;
            t.selected_cells_at(|entry| cells += usize::from(entry.is_some()));
            let text = t.selection_text();
            assert!(text.is_none() || t.has_selection());
            for line in 0..t.size().rows {
                if let Some((start, end)) = t.selected_columns(line) { assert!(start <= end && end < t.size().cols, "{start}..={end}"); }
                let columns = t.selected_columns(line);
                t.visible_row_with_selection(line, columns, |_| {});
            }
            if (0..t.size().rows).all(|line| t.selected_columns(line).is_none()) && t.history() == 0 { assert_eq!((text, cells), (None, 0)); }
        }
    });
}

fn disturb(random: &mut Random, t: &mut Terminal, wide: bool) {
    match random.below(24) {
        0..=2 => t.resize(if wide { random_size(random) } else { Size::new(t.size().cols, 1 + random.below(9)) }),
        3..=7 => t.scroll(Scroll::Delta(random.below(9) as i32 - 3)),
        8 => t.scroll(*random.pick(&[Scroll::Top, Scroll::Bottom])),
        9 if random.below(3) == 0 => t.clear_display(random.below(2) == 0),
        10 if random.below(3) == 0 => t.clear_history(),
        11 if random.below(3) == 0 => {
            let options = Options { scrollback: random.below(30), ..t.options().clone() };
            t.set_options(options);
        }
        _ => {}
    }
}

fn buffer(t: &Terminal) -> Vec<Vec<Cell>> {
    let (top, bottom) = t.buffer_lines();
    (top..=bottom).map(|line| t.term.grid()[Line(line)][..].to_vec()).collect()
}

#[test]
fn split_and_whole_reads_leave_the_same_valid_grid_and_view() {
    random::rounds(80, |random| {
        let size = random_size(random);
        let scrollback = *random.pick(&[0, 4, 300]);
        let mut whole = terminal(size, scrollback);
        let mut split = terminal(size, scrollback);
        for _ in 0..40 {
            let bytes: String = (0..1 + random.below(6)).map(|_| output(random, whole.size())).collect();
            let before = (whole.history_coordinates(), whole.display_offset());
            let alt = whole.mode().contains(TermMode::ALT_SCREEN);
            whole.feed_replay(bytes.as_bytes());
            let step = 1 + random.below(7);
            for chunk in bytes.as_bytes().chunks(step) { split.feed_replay(chunk); }
            let after = whole.history_coordinates();
            if before.1 != 0 && before.0.0 == after.0 && !alt {
                let expected = (before.1 + (after.1 - before.0.1) as usize).min(whole.history());
                assert_eq!(whole.display_offset(), expected, "{bytes:?}");
            }
            grid::check(&mut whole);
            assert_eq!(split.term.grid().cursor, whole.term.grid().cursor, "{bytes:?} in {step}");
            assert_eq!((split.display_offset(), split.mode()), (whole.display_offset(), whole.mode()), "{bytes:?} in {step}");
            assert!(buffer(&split) == buffer(&whole), "{bytes:?} in {step}\n{}\n{}", split.debug_dump(), whole.debug_dump());
            let mut same = random.clone();
            disturb(random, &mut whole, true);
            disturb(&mut same, &mut split, true);
            grid::check(&mut whole);
            assert!(buffer(&split) == buffer(&whole));
        }
    });
}

fn all_matches(search: &Search, t: &Terminal) -> Vec<VisibleMatch> {
    let mut found = search.visible(t.history(), t.history() + t.size().rows, t.size().cols);
    for hit in &mut found { hit.current = false; }
    found
}

#[test]
fn incremental_search_finds_what_a_full_rescan_finds() {
    let queries = [("a", false, false), ("ab", false, false), ("aa", false, false), ("aab", false, false), ("界", false, false), ("b界", false, false), ("é", false, false),
        ("a+", true, false), ("a+b", true, false), ("[ab]界", true, false), ("ab", false, true)];
    random::rounds(120, |random| {
        let t = terminal(random_size(random), *random.pick(&[0, 4, 300]));
        let shared = FairMutex::new(t);
        let &(query, regex, whole_word) = random.pick(&queries);
        let options = SearchOptions { regex, whole_word, case_sensitive: false };
        for step in 0..30 {
            if step == 0 || random.below(10) == 0 {
                if random.below(2) == 0 { shared.lock().set_search(query, options).unwrap(); }
                else { search_index::run_scoped(&shared, query, options, &std::sync::atomic::AtomicBool::new(false), None, |_| {}); }
            }
            let mut t = shared.lock();
            let mut log = String::new();
            for _ in 0..1 + random.below(3) {
                let bytes = output(random, t.size());
                log.push_str(&bytes);
                t.feed(bytes.as_bytes());
            }
            if random.below(3) == 0 { disturb(random, &mut t, true); }
            if random.below(4) == 0 { t.search_step(random.below(2) == 0); }
            t.search_status();
            let mut full = Search::for_query(search::compile(query, options).unwrap(), query, options);
            full.refresh(&t.term);
            let found = t.search.as_ref().unwrap();
            assert_eq!(all_matches(found, &t), all_matches(&full, &t), "{query:?} after {log:?} at step {step}\n{}", t.debug_dump());
        }
    });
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
fn rows_with_an_unchanged_generation_show_unchanged_cells() {
    random::rounds(120, |random| {
        let mut t = terminal(random_size(random), *random.pick(&[0, 4, 300]));
        let mut shown = visible_cells(&t);
        let mut generations = t.row_generations().to_vec();
        for _ in 0..50 {
            let mut log = String::new();
            if random.below(12) == 0 { t.protect_input(b"ab"); }
            for _ in 0..random.below(4) {
                let bytes = output(random, t.size());
                log.push_str(&bytes);
                t.feed(bytes.as_bytes());
            }
            if random.below(4) == 0 { disturb(random, &mut t, true); }
            let cells = visible_cells(&t);
            let current = t.row_generations().to_vec();
            assert_eq!(current.len(), t.size().rows);
            for (line, (old, new)) in generations.iter().zip(&current).enumerate() {
                assert!(old != new || shown[line] == cells[line], "row {line} after {log:?}\n{}", t.debug_dump());
            }
            (shown, generations) = (cells, current);
        }
    });
}

#[test]
fn bounded_repeats_show_the_same_screen_as_every_repeat_would() {
    random::rounds(60, |random| {
        let size = random_size(random);
        let setup: String = (0..12).map(|_| output(random, size)).collect::<String>().replace("\x1b[?2026h", "");
        let symbol = *random.pick(&["x", "界", "é", "e\u{301}", "\u{1f3fd}", "\u{1f1e6}", "\u{1112}", "\u{200d}"]);
        let last = symbol.chars().last().unwrap();
        let count = 1 + random.below(size.cols * (size.rows + 9)) + if random.below(3) == 0 { random.below(9000) } else { 0 };
        let times = 1 + random.below(3);
        let start = |scrollback| {
            let mut t = terminal(size, scrollback);
            t.feed(setup.as_bytes());
            t.feed(symbol.as_bytes());
            t
        };
        let mut every = start(300);
        every.feed(last.to_string().repeat(count * times).as_bytes());
        let mut bounded = start(300);
        let sequence = format!("{}{count}{}", random.pick(&["\x1b[", "\x1b[\0", "\x1b]2;x\x1b[", "\x1bP+x\x1b\x1b["]), random.pick(&["b", ";7b", ":3b", "\0b"]));
        let step = 1 + random.below(sequence.len());
        for chunk in sequence.repeat(times).as_bytes().chunks(step) { bounded.feed(chunk); }
        assert_eq!(bounded.term.grid().cursor, every.term.grid().cursor, "{count} of {symbol:?} after {setup:?}");
        assert!(visible_cells(&bounded) == visible_cells(&every), "{count} of {symbol:?} after {setup:?}\n{}\n{}", bounded.debug_dump(), every.debug_dump());
        grid::check(&mut bounded);
    });
}

#[test]
fn joined_repeats_stop_once_a_whole_period_leaves_the_screen_unchanged() {
    let size = Size::new(40, 10);
    let period = 20 * graphemes::LIMIT;
    for (symbol, limit) in [("\u{1f3fd}", 14 * period + 20 * 3 * period), ("\u{1f1e6}", 14 * period + 20 * 3 * period), ("\u{1112}", 14 * period + 20 * 3 * period), ("\u{1112}\u{1161}", 20 * 3 * graphemes::LIMIT)] {
        for setup in ["\x1b[?2027h", "\x1b[?2027h\x1b[3;7r\x1b[5;1H", "\x1b[?2027h\x1b[?1049h", "\x1b[?2027h\x1b[?7l"] {
            let last = symbol.chars().last().unwrap();
            let mut bounded = terminal(size, 100);
            bounded.feed(format!("top{setup}{symbol}").as_bytes());
            let mut every = terminal(size, 100);
            every.feed(format!("top{setup}{symbol}").as_bytes());
            every.feed(last.to_string().repeat(2 * 20_001).as_bytes());
            bounded.feed("\x1b[20001b".repeat(2).as_bytes());
            assert!(visible_cells(&bounded) == visible_cells(&every), "{symbol:?} after {setup:?}");
            assert_eq!(bounded.term.grid().cursor, every.term.grid().cursor);
            command_handler::INPUTS.set(0);
            bounded.feed("\x1b[65535b".repeat(20).as_bytes());
            let inputs = command_handler::INPUTS.get();
            assert!(inputs <= limit, "{inputs} inputs for {symbol:?} after {setup:?}");
        }
    }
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

#[test]
fn a_direct_selection_search_finds_what_the_buffer_cursor_finds() {
    use crate::selection_search::{Prepared, Step};
    let mut line = terminal(Size::new(20, 3), 10);
    line.feed("b界 a界 b界".as_bytes());
    assert_eq!(line.selection_search("界", 0, 0, false), Some(Point::new(Line(0), Column(1))));
    random::rounds(120, |random| {
        let mut t = terminal(random_size(random), *random.pick(&[0, 4, 300]));
        for _ in 0..12 {
            let bytes = output(random, t.size());
            t.feed(bytes.as_bytes());
            disturb(random, &mut t, true);
            let (top, bottom) = t.buffer_lines();
            for query in ["a", "ab", "aa", "aab", "界", "b界", "é", "界a"] {
                let mut prepared = Prepared::new(query).unwrap();
                for backwards in [false, true] {
                    let line = top + random.below((bottom - top + 1) as usize) as i32;
                    let col = random.below(t.size().cols);
                    let mut cursor = prepared.cursor(&t, line, col, backwards);
                    let expected = loop {
                        match cursor.step(&t) {
                            Step::Pending => {}
                            Step::Found(point) => break Some(point),
                            Step::Absent => break None,
                            Step::Changed => panic!(),
                        }
                    };
                    assert_eq!(t.selection_search(query, line, col, backwards), expected, "{query} from {line},{col} backwards={backwards} after {bytes:?}");
                }
            }
        }
    });
}
