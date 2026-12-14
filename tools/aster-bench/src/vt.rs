use crate::runner::{Bench, Scale, Work};
use aster_core::secret_mask::{Patterns, PemState};
use aster_vt::search::SearchOptions;
use aster_vt::search_index::{run_with_lines, Update};
use aster_vt::{FairMutex, Options, Scroll, Size, Terminal};
use std::fmt::Write;
use std::hint::black_box;
use std::sync::{atomic::AtomicBool, Arc};

pub fn benchmarks() -> Vec<Bench> {
    vec![
        feed("vt/feed_ascii", "build 01234 src/worker.rs completed in 022 ms with no warnings\r\n", 0),
        feed("vt/feed_sgr_heavy", "\x1b[1;34msrc/\x1b[0;36mworker.rs\x1b[0m:42:9 \x1b[1;33mwarning\x1b[0m: unused \x1b[32mvalue\x1b[0m\r\n", 0),
        feed("vt/feed_unicode", "界面 表格 漢字 カタカナ e\u{301} a\u{308} n\u{303} 🧪 🌐\r\n", 0),
        Bench::new("vt/feed_redraw", |scale| {
            let frame = screen(Size::new(120, 40));
            stream(scale, &frame, 0)
        }),
        Bench::new("vt/feed_long_lines", |scale| {
            let line = "0123456789abcdef".repeat(scale.pick(4096, 32)) + "\r\n";
            stream(scale, &line, 0)
        }),
        feed("vt/feed_scrollback", "INFO [00042] worker accepted record from upstream and finished processing\r\n", 10_000),
        feed("vt/feed_osc", "\x1b]2;build status\x07\x1b]8;id=src;https://example.invalid/src/42\x1b\\src/42\x1b]8;;\x1b\\\r\n", 0),
        Bench::new("vt/resize_reflow", reflow),
        Bench::new("vt/visible_cells", visible),
        Bench::new("vt/search_first", |scale| search(scale, "issue 00", false)),
        Bench::new("vt/search_refined", |scale| search(scale, "issue 00", true)),
        Bench::new("vt/search_many", |scale| search(scale, "worker", false)),
        Bench::new("vt/mask_secrets", mask),
    ]
}

fn terminal(cols: usize, rows: usize, scrollback: usize) -> Terminal {
    Terminal::new(Size::new(cols, rows), Options { scrollback, ..Options::default() }, Arc::new(|event| { black_box(event); }))
}

pub fn screen(size: Size) -> String {
    let mut result = String::new();
    for row in 1..=size.rows {
        for col in (0..size.cols).step_by(12) {
            let color = (row + col / 12) % 6;
            let text = &"task-1234-ok"[..12.min(size.cols - col)];
            write!(result, "\x1b[{row};{}H\x1b[3{color};44m{text}", col + 1).unwrap();
        }
    }
    result.push_str("\x1b[0m");
    result
}

fn feed(name: &'static str, text: &'static str, scrollback: usize) -> Bench {
    Bench::new(name, move |scale| stream(scale, text, scrollback))
}

fn stream(scale: Scale, text: &str, scrollback: usize) -> Work {
    let mut term = terminal(120, 40, scrollback);
    let bytes = text.repeat(scale.pick(2 * 1024 * 1024, 512).div_ceil(text.len()));
    let len = bytes.len();
    Work::new(move || {
        for chunk in black_box(bytes.as_bytes()).chunks(8192) { term.feed(chunk); }
        black_box(&term);
    }).throughput(len)
}

fn reflow(scale: Scale) -> Work {
    let lines = scale.pick(10_000, 32);
    let mut term = terminal(120, 16, lines * 3);
    term.feed(format!("{}\r\n", "abcdefghij".repeat(11)).repeat(lines).as_bytes());
    let history = term.history();
    Work::new(move || {
        term.resize(Size::new(72, 16));
        black_box(&term);
        term.resize(Size::new(120, 16));
        assert_eq!(term.history(), history);
    })
}

fn visible(scale: Scale) -> Work {
    let mut term = terminal(scale.pick(120, 36), scale.pick(40, 6), 0);
    term.feed(screen(term.size()).as_bytes());
    let mut cells = Vec::with_capacity(term.size().cols * term.size().rows);
    Work::new(move || {
        cells.clear();
        black_box(term.row_generations());
        for row in 0..term.size().rows {
            term.visible_row(row, |v| cells.push((v.cell.c, v.cell.fg, v.cell.bg, v.cell.flags, v.selected)));
        }
        black_box(&cells);
    })
}

fn index(term: &FairMutex<Terminal>, query: &str) -> usize {
    let matcher = |line: &str, hit: &mut dyn FnMut(std::ops::Range<usize>)| {
        for (start, _) in line.match_indices(query) { hit(start..start + query.len()); }
    };
    let options = SearchOptions { case_sensitive: true, ..Default::default() };
    let mut complete = false;
    run_with_lines(term, query, options, &AtomicBool::new(false), None, Some(&matcher), |update| complete = update == Update::Complete);
    assert!(complete);
    term.lock().search_status().unwrap().count
}

fn search(scale: Scale, query: &'static str, refine: bool) -> Work {
    let lines = scale.pick(100_000, 120);
    let mut term = terminal(48, 40, lines);
    let mut text = String::new();
    let mut expected = 0;
    for i in 0..lines {
        let status = if i % 10 == 0 { "issue" } else { "ready" };
        if i != 0 { text.push_str("\r\n"); }
        let row = format!("worker {status} {i:05} request processed");
        expected += usize::from(row.contains(query));
        text.push_str(&row);
    }
    term.feed(text.as_bytes());
    assert_eq!(term.history() + term.size().rows, lines);
    Work::prepared(FairMutex::new(term), move |term| {
        term.lock().clear_search();
        term.lock().scroll(Scroll::Bottom);
        if refine {
            assert_eq!(index(term, "issue"), lines / 10);
            term.lock().restart_search();
        }
    }, move |term| assert_eq!(index(term, black_box(query)), expected))
}

fn mask(scale: Scale) -> Work {
    let lines = scale.pick(50_000, 50);
    let mut term = terminal(64, 20, lines);
    let mut input = String::new();
    for i in 0..lines {
        let message = if i % 10 == 0 { "token=synthetic-value" } else { "operation successful" };
        write!(input, "worker {i:05} request completed {message}\r\n").unwrap();
    }
    term.feed(input.as_bytes());
    let patterns = Patterns::compile(&[]).0;
    let mut text = String::new();
    Work::new(move || {
        let mut pem = PemState::default();
        let mut row = -(term.history() as i32);
        let mut count = 0;
        while row < term.size().rows as i32 {
            row = term.read_logical_text(row, &mut text);
            count += black_box(patterns.spans(&text, &mut pem)).len();
        }
        assert_eq!(count, lines / 10);
    })
}
