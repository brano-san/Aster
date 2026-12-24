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
        feed("vt/feed_erase_line", "build step\x1b[K\r\n", 0),
        feed("vt/feed_osc", "\x1b]2;build status\x07\x1b]8;id=src;https://example.invalid/src/42\x1b\\src/42\x1b]8;;\x1b\\\r\n", 0),
        Bench::new("vt/feed_64k_block", feed_block),
        Bench::new("vt/resize_reflow", reflow),
        Bench::new("vt/first_resize", first_resize),
        Bench::new("vt/visible_cells", visible),
        Bench::new("vt/search_first", |scale| search(scale, "issue 00", false)),
        Bench::new("vt/search_refined", |scale| search(scale, "issue 00", true)),
        Bench::new("vt/search_many", |scale| search(scale, "worker", false)),
        Bench::new("vt/mask_secrets", mask),
        Bench::new("vt/protected_fixture", protected_fixture),
        Bench::new("vt/protected_idle", |s| protected_idle(s, false)),
        Bench::new("vt/protected_idle_archive", |s| protected_idle(s, true)),
        Bench::new("vt/search_stream", search_stream),
        Bench::new("vt/search_mixed", search_mixed),
        Bench::new("vt/search_pending", search_pending),
        Bench::new("vt/search_long_tail", search_long_tail),
        Bench::new("vt/scroll_region", scroll_region),
        Bench::new("vt/height_resize", height_resize),
        Bench::new("vt/width_resize", width_resize),
        Bench::new("vt/match_scroll", |s| matched(s, true)),
        Bench::new("vt/match_revisit", |s| matched(s, false)),
        Bench::new("vt/image_overwrite", image_overwrite),
        Bench::new("vt/stream_boundaries", stream_boundaries),
        Bench::new("vt/archive_feed", archive_feed),
        Bench::new("vt/review_archive", archive_feed),
        Bench::new("vt/review_ascii", |s| shared_stream(s,b"build step complete\r\n")),
        Bench::new("vt/review_sgr", |s| shared_stream(s,b"\x1b[34;1mtest\x1b[0m\r\n")),
        Bench::new("vt/review_osc", |s| shared_stream(s,b"\x1b]8;;https://example.invalid\x1b\\doc\x1b]8;;\x1b\\\r\n")),
        Bench::new("vt/review_mixed", |s| shared_stream(s,b"\x1b[31moutput\x1b[0m\x1b_Ga=T,f=24,s=1,v=1,i=1,C=1;AQID\x1b\\\r\n")),
        Bench::new("vt/review_dense", dense_eviction),
        Bench::new("vt/review_long_literal", long_literal),
        Bench::new("vt/review_overview", |s| indexed_stream(s,true)),
        Bench::new("vt/review_hidden", |s| animated_sources(s,true)),
        Bench::new("vt/animated_tiles", animated_tiles),
        Bench::new("vt/decode_rgba", decode_rgba),
        Bench::new("vt/compose", compose),
        Bench::new("vt/rewind_cursor", rewind_cursor),
        feed("vt/progress_percent", "50% ", 0),
        feed("vt/report_cwd", "\x1b]7;file://host/src/worker/project/build/release\x07", 0),
        Bench::new("vt/height_resize_alt_marks", height_resize_alt_marks),
        Bench::new("vt/watch_osc_append", |s| watch(s,true,false,false)),
        Bench::new("vt/watch_osc_coalesced", |s| watch(s,true,false,true)),
        Bench::new("vt/watch_miss", |s| watch(s,false,false,false)),
        Bench::new("vt/watch_miss_echo", |s| watch(s,false,true,false)),
        Bench::new("vt/search_run_bytes", |s| dense_search(s,"a","a")),
        Bench::new("vt/search_run_gaps", |s| dense_search(s,"aaa b  a","a")),
        Bench::new("vt/preview_dense_unicode", |s| dense_search(s,"я","я")),
        Bench::new("vt/search_run_15", |s| short_runs(s,15)),
        Bench::new("vt/search_run_16", |s| short_runs(s,16)),
        Bench::new("vt/search_run_17", |s| short_runs(s,17)),
        Bench::new("vt/search_run_32", |s| short_runs(s,32)),
        Bench::new("vt/search_run_suffix", |s| short_runs(s,80)),
        Bench::new("vt/search_unicode_1", |s| unicode_rows(s,1)),
        Bench::new("vt/search_unicode_50", |s| unicode_rows(s,50)),
        Bench::new("vt/search_unicode_100", |s| unicode_rows(s,100)),
        Bench::new("vt/match_scroll_fill", scroll_fill),
        Bench::new("vt/search_mixed_prefix", search_mixed_prefix),
        Bench::new("vt/search_nullable_wrap", search_nullable_wrap),
        Bench::new("vt/saved_tail_indexed", saved_tail_indexed),
        Bench::new("vt/command_hits_same_row", |s| command_hits_same_row(s,false)),
        Bench::new("vt/command_hits_compact", |s| command_hits_same_row(s,true)),
        Bench::new("vt/decode_burst", decode_burst),
        Bench::new("vt/tiles_steady", |s| tiles_steady(s,false)),
        Bench::new("vt/static_tiles_scrolled_out", |s| tiles_steady(s,true)),
        Bench::new("vt/archive_fill", archive_fill),
        Bench::new("vt/rewind_after_echo", |s| rewind_changed(s,false)),
        Bench::new("vt/rewind_combining", |s| rewind_changed(s,true)),
        Bench::new("vt/title_tables", title_tables),
        Bench::new("vt/combining_live", |s| stream(s,"e\u{301}",25_000)),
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

fn first_resize(_: Scale) -> Work {
    Work::new(|| {
        let mut term = terminal(80, 24, 10_000);
        term.resize(Size::new(136, 47));
        black_box(&term);
    })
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

fn protected_fixture(scale: Scale) -> Work {
    let mut term = Terminal::new(Size::new(120, 40), Options::default(), Arc::new(|_| {}));
    assert!(term.enable_fixture_recording());
    let data = b"build 01234 src/worker.rs completed in 022 ms\r\n".repeat(scale.pick(4096, 4));
    term.feed(&data);
    term.protect_input(b"private");
    term.feed_session_output(b"private\r\n");
    let source = FairMutex::new(term);
    Work::new(move || {
        aster_vt::fixture::Fixture::capture_shared(&source, Some(|stream: &mut [u8]| stream[..5].fill(b'*'))).unwrap()
    }).throughput(data.len())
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

fn protected_idle(scale: Scale, archive: bool) -> Work {
    let mut term = terminal(120, 40, 100);
    if archive { term.archive_limit(8); }
    term.protect_input(b"private-input");
    term.feed(b"private-input\r\n\x1b]133;A\x07\x1b]133;C\x07");
    let bytes = "worker finished processing the current record\r\n".repeat(scale.pick(8192, 64));
    let len = bytes.len();
    Work::new(move || {
        for chunk in bytes.as_bytes().chunks(8192) {
            assert_eq!(term.feed_session_output(black_box(chunk)).as_ref(), chunk);
        }
    }).throughput(len)
}

fn search_stream(scale: Scale) -> Work { indexed_stream(scale,false) }

fn indexed_stream(scale: Scale, overview: bool) -> Work {
    let lines = scale.pick(25_000, 32);
    let mut t = terminal(80, 24, lines);
    let row = "a ".repeat(40) + "\r\n";
    t.feed(row.repeat(lines + 24).as_bytes());
    t.set_search("a", SearchOptions::default()).unwrap();
    let expected = t.search_status().unwrap().count;
    Work::new(move || {
        t.feed(row.as_bytes());
        assert_eq!(t.search_status().unwrap().count, expected);
        black_box(t.visible_matches());
        if overview { black_box(t.search_overview()); }
    })
}

fn search_mixed(scale: Scale) -> Work {
    let lines = scale.pick(100_000, 160);
    let mut t = terminal(64, 24, lines);
    t.feed("task ready\r\n".repeat(lines).as_bytes());
    t.feed("界".as_bytes());
    Work::prepared(FairMutex::new(t), |term| term.lock().clear_search(),
        move |term| assert_eq!(index(term, black_box("ready")), lines))
}

fn search_long_tail(scale: Scale) -> Work {
    let len = scale.pick(2_000_000, 8000);
    let mut t = terminal(80, 24, 25_000);
    t.feed(&vec![b'a';len]);
    t.set_search("xyz",SearchOptions::default()).unwrap();
    let chunk = vec![b'a';scale.pick(8192,80)];
    Work::new(move || {
        t.feed(black_box(&chunk));
        assert_eq!(t.search_status().unwrap().count,0);
    })
}

fn search_pending(scale: Scale) -> Work {
    let mut t = terminal(128, 24, 25_000);
    t.feed(&vec![b'a'; scale.pick(2 * 1024 * 1024, 4096)]);
    Work::prepared(FairMutex::new(t), |term| term.lock().clear_search(),
        move |term| assert_eq!(index(term, black_box("xyz")), 0))
}

fn marked(scale: Scale, cols: usize) -> Terminal {
    let mut t = terminal(cols, 60, 25_000);
    t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07run\r\n\x1b]133;C\x07done\x1b]133;D;0\x07\r\n".repeat(scale.pick(5000, 40)).as_slice());
    t
}

fn scroll_region(scale: Scale) -> Work {
    let mut t = marked(scale, 80);
    t.feed(b"\x1b[2;23r\x1b[23;1H");
    Work::new(move || { t.feed(b"\n"); black_box(&t); })
}

fn height_resize(scale: Scale) -> Work {
    let mut t = marked(scale, 200);
    Work::new(move || {
        t.resize(Size::new(200, 61));
        t.resize(Size::new(200, 60));
        black_box(&t);
    })
}

fn matched(scale: Scale, scroll: bool) -> Work {
    let mut t = terminal(120, 24, 25_000);
    let rule: Arc<str> = "match".into();
    t.watch_lines(Some(Arc::new(move |text| text.match_indices('a').map(|(start,_)| aster_vt::matched_lines::Hit {
        rule: rule.clone(), start, collect: true, notify: false
    }).collect())));
    let count = scale.pick(1000, 12);
    t.feed(&vec![b'a'; count]);
    if scroll { t.feed(&b"\r\n".repeat(25_024)); }
    let bytes = if scroll { b"\n".repeat(256) } else { b"b\x08".to_vec() };
    Work::prepared(t, move |t| {
        if scroll {
            assert_eq!(t.history(),25_000);
            t.feed(&vec![b'a'; count]);
            t.feed(b"\r\n");
        }
    }, move |t| {
        t.feed(black_box(&bytes));
        black_box(t.collected_lines().next_back());
    })
}

fn image_overwrite(scale: Scale) -> Work {
    let mut t = terminal(120, 40, 1024);
    t.feed(b"\x1b_Ga=t,f=24,s=1,v=1,i=1;AQID\x1b\\");
    for id in 1..=scale.pick(256, 4) {
        t.feed(format!("\x1b_Ga=p,i=1,p={id},C=1\x1b\\").as_bytes());
    }
    let bytes = b"\x1b[H".iter().copied().chain(vec![b'x'; 120 * 39]).collect::<Vec<_>>();
    let len = bytes.len();
    Work::new(move || { t.feed(black_box(&bytes)); black_box(&t); }).throughput(len)
}

fn feed_block(scale: Scale) -> Work {
    let mut term = terminal(200, 60, 10_000);
    let line = format!("{}\r\n", "x".repeat(126));
    let block = line.repeat(scale.pick(64 * 1024, 256) / line.len());
    let len = block.len();
    Work::new(move || term.feed(black_box(block.as_bytes()))).throughput(len)
}

fn stream_boundaries(scale: Scale) -> Work {
    let shared = FairMutex::new(terminal(80, 24, 0));
    let mut data = vec![7; scale.pick(8188, 24)];
    data.extend_from_slice(b"\x1b[0m");
    let len = data.len();
    Work::new(move || Terminal::feed_shared(&shared, black_box(&data), |clean, _| { black_box(clean); })).throughput(len)
}

fn archive_feed(scale: Scale) -> Work {
    let mut term = terminal(80, 24, 100);
    term.archive_limit(8);
    let shared = FairMutex::new(term);
    let bytes = b"abc 0123456789 worker finished successfully\r\n".repeat(scale.pick(8192, 32));
    let len = bytes.len();
    Work::new(move || {
        for chunk in bytes.chunks(8192) { Terminal::feed_shared(&shared, black_box(chunk), |_, _| {}); }
    }).throughput(len)
}

fn animated_tiles(scale: Scale) -> Work { animated_sources(scale,false) }

fn animated_sources(scale: Scale, hidden: bool) -> Work {
    let mut t = terminal(120, 40, 0);
    t.feed(b"\x1b_Ga=T,U=1,f=24,s=1,v=1,i=42,c=1,r=1;AQID\x1b\\\x1b_Ga=f,f=24,s=1,v=1,i=42,z=30;BwgJ\x1b\\\x1b_Ga=a,i=42,r=1,z=30,s=3\x1b\\");
    if hidden {
        t.feed(b"\x1b_Ga=T,U=1,f=24,s=1,v=1,i=43,c=1,r=1;AQID\x1b\\\x1b_Ga=f,f=24,s=1,v=1,i=43,z=30;BwgJ\x1b\\\x1b_Ga=a,i=43,r=1,z=30,s=3\x1b\\");
    }
    t.feed(b"\x1b[38;2;0;0;42m");
    let count = scale.pick(4800, 24);
    t.feed("\u{10eeee}\u{305}\u{305}".repeat(count).as_bytes());
    let mut now = std::time::Instant::now();
    Work::new(move || {
        now += std::time::Duration::from_millis(32);
        black_box(t.animate_images(now));
        assert_eq!(t.visible_images().inspect(|image| { black_box(image); }).count(), count);
    })
}

fn raw_image(side: usize) -> String {
    format!("\x1b_Ga=T,f=32,s={side},v={side},C=1,i=8;{}\x1b\\", "AQID".repeat(side * side * 4 / 3))
}

fn decode_rgba(scale: Scale) -> Work {
    let mut t = terminal(80, 24, 0);
    let data = raw_image(scale.pick(768, 6));
    Work::new(move || {
        t.feed(black_box(data.as_bytes()));
        assert!(t.image_memory() > 0);
    })
}

fn compose(scale: Scale) -> Work {
    let mut t = terminal(80, 24, 0);
    t.feed(raw_image(scale.pick(1536, 24)).as_bytes());
    t.feed(b"\x1b_Ga=f,f=24,s=1,v=1,i=8;AQID\x1b\\");
    Work::new(move || {
        t.feed(black_box(b"\x1b_Ga=c,c=1,r=2,i=8,w=16,h=16\x1b\\"));
        black_box(&t);
    })
}

fn rewind_cursor(scale: Scale) -> Work {
    let mut t = terminal(scale.pick(160, 12), scale.pick(50, 4), 0);
    t.feed(b"\x1b[?1049hframe");
    let mut now = std::time::Instant::now();
    let mut odd = false;
    Work::new(move || {
        odd = !odd;
        t.feed(if odd { b"\x1b[2G" } else { b"\x1b[3G" });
        now += std::time::Duration::from_millis(251);
        t.sample_rewind(now);
        black_box(&t);
    })
}

fn width_resize(scale: Scale) -> Work {
    let mut t = marked(scale, 80);
    Work::new(move || {
        t.resize(Size::new(72, 60));
        t.resize(Size::new(80, 60));
        black_box(&t);
    })
}

fn shared_stream(scale: Scale, pattern: &[u8]) -> Work {
    let shared = FairMutex::new(terminal(80,24,0));
    let bytes = pattern.repeat(scale.pick(8192,128)/pattern.len());
    let len = bytes.len();
    Work::new(move || Terminal::feed_shared(&shared,black_box(&bytes),|text,_| { black_box(text); })).throughput(len)
}

fn dense_eviction(scale: Scale) -> Work {
    let history = scale.pick(25_000,40);
    let mut t = terminal(80,24,history);
    t.feed(&vec![b'a';(history+24)*80]);
    t.set_search("aaa",Default::default()).unwrap();
    Work::new(move || {
        t.feed(&[b'a';80]);
        assert_eq!(t.search_status().unwrap().count,(history+24)*80/3);
    })
}

fn long_literal(scale: Scale) -> Work {
    let rows = scale.pick(25_000,200);
    let mut t = terminal(16,24,rows);
    t.feed(&vec![b'a';rows*16]);
    let query = "b".repeat(scale.pick(1024,32));
    Work::prepared(FairMutex::new(t),|term| term.lock().clear_search(),move |term| assert_eq!(index(term,&query),0))
}

fn height_resize_alt_marks(scale: Scale) -> Work {
    let mut t = marked(scale,200);
    t.feed(b"\x1b[?1049h");
    Work::new(move || {
        t.resize(Size::new(200,61));
        t.resize(Size::new(200,60));
        black_box(&t);
    })
}

fn watch(scale: Scale, osc: bool, echo: bool, coalesce: bool) -> Work {
    let mut t = terminal(120,24,1000);
    if echo {
        t.protect_input(b"private-input");
        t.feed(b"\r\n\x1b]133;A\x07");
    }
    let matcher: aster_vt::matched_lines::Matcher = Arc::new(|s| {
        assert!(!black_box(s).contains("ZZZ"));
        Vec::new()
    });
    if coalesce { t.watch_appended_lines(matcher); } else { t.watch_lines(Some(matcher)); }
    let data = if osc {
        "x\x1b]8;;\x07".repeat(scale.pick(32768,32)) + "\r\n"
    } else {
        ("x".repeat(80) + "\r\n").repeat(scale.pick(100_000,20))
    };
    let len = data.len();
    Work::new(move || {
        for chunk in data.as_bytes().chunks(8192) { t.feed(chunk); }
        black_box(&t);
    }).throughput(len)
}

fn dense_search(scale: Scale, pattern: &str, query: &'static str) -> Work {
    let rows = scale.pick(25_000,60);
    let mut t = terminal(80,24,rows);
    let row = pattern.repeat(80/pattern.chars().count());
    t.feed((row+"\r\n").repeat(rows).as_bytes());
    Work::prepared(FairMutex::new(t),|term| term.lock().clear_search(),move |term| index(term,query))
}

fn search_mixed_prefix(scale: Scale) -> Work {
    let rows = scale.pick(100_000,120);
    let mut t = terminal(48,24,rows);
    t.feed("界\r\n".as_bytes());
    t.feed("worker ready\r\n".repeat(rows).as_bytes());
    Work::prepared(FairMutex::new(t),|term| term.lock().clear_search(),move |term| assert_eq!(index(term,"worker"),rows))
}

fn search_nullable_wrap(scale: Scale) -> Work {
    let mut t = terminal(80,24,25_000);
    t.feed(&vec![b'a';scale.pick(800_000,2400)]);
    Work::prepared(FairMutex::new(t),|term| term.lock().clear_search(),move |term| {
        let options = SearchOptions { regex:true,..Default::default() };
        aster_vt::search_index::run(term,"a*",options,&AtomicBool::new(false),|_| {});
        black_box(term.lock().search_status())
    })
}

fn saved_tail_indexed(scale: Scale) -> Work {
    let n = scale.pick(100_000,40);
    let mut t = terminal(24,60,n);
    t.feed(&b"\x1b]7;file:///work\x07\x1b]133;A\x07$ \x1b]133;B\x07run\x1b]133;C\x07done\x1b]133;D;0\x07\r\n".repeat(n));
    Work::new(move || t.saved_tail(scale.pick(1000,10)))
}

fn command_hits_same_row(scale: Scale, compact: bool) -> Work {
    use aster_vt::{Point,Line,Column};
    let width = scale.pick(4096,64);
    let mut t = terminal(width,3,0);
    t.feed(&vec![b'a';width]);
    let mut re = aster_vt::search::compile("a",Default::default()).unwrap();
    let scope = (Point::new(Line(0),Column(0)),Point::new(Line(0),Column(width-1)));
    Work::new(move || if compact {
        t.compact_command_matches(&mut re,0..=0,160,scope,Default::default(),false)
    } else {
        t.buffer_matches(&mut re,0,0,160,Some(scope))
    })
}

fn decode_burst(scale: Scale) -> Work {
    let shared = FairMutex::new(terminal(80,24,0));
    Work::new(move || {
        for _ in 0..scale.pick(128,2) {
            Terminal::feed_shared(&shared,b"\x1b_Ga=T,f=24,s=1,v=1,i=1,C=1;AQID\x1b\\",|_,_| {});
        }
        assert!(shared.lock().image_memory() > 0);
    })
}

fn tiles_steady(scale: Scale, hidden: bool) -> Work {
    let mut t = terminal(120,40,100);
    t.feed(b"\x1b_Ga=T,U=1,f=24,s=1,v=1,i=42,c=1,r=1;AQID\x1b\\\x1b[38;2;0;0;42m");
    let count = scale.pick(4800,24);
    t.feed("\u{10eeee}\u{305}\u{305}".repeat(count).as_bytes());
    if hidden { t.feed(&[b'\n';40]); }
    Work::new(move || {
        black_box(t.animate_images(std::time::Instant::now()));
        assert_eq!(t.visible_images().inspect(|i| { black_box(i); }).count(),if hidden { 0 } else { count });
    })
}

fn archive_fill(scale: Scale) -> Work {
    let rows = scale.pick(100_000,80);
    let data = ("x".repeat(79)+"\r\n").repeat(rows);
    Work::prepared(FairMutex::new(terminal(80,24,0)),move |shared| {
        let mut t = terminal(80,24,rows);
        t.archive_limit(8);
        *shared = FairMutex::new(t);
    },move |shared| {
        for chunk in data.as_bytes().chunks(8192) { Terminal::feed_shared(shared,chunk,|_,_| {}); }
    })
}

fn rewind_changed(scale: Scale, combining: bool) -> Work {
    let mut t = terminal(scale.pick(160,12),scale.pick(50,4),0);
    t.protect_input(b"private-input");
    t.feed(b"\r\n\x1b]133;A\x07\x1b[?1049h");
    t.feed("e\u{301}".repeat(t.size().rows*t.size().cols).as_bytes());
    let mut now = std::time::Instant::now();
    let mut odd = false;
    Work::new(move || {
        odd = !odd;
        t.feed(if odd { b"\x1b[2G" } else { b"\x1b[3G" });
        if combining { t.feed(if odd { b"\x1b[Ha" } else { b"\x1b[Hb" }); }
        now += std::time::Duration::from_millis(251);
        t.sample_rewind(now);
        black_box(&t);
    })
}

fn title_tables(scale: Scale) -> Work {
    let mut t = terminal(80,24,0);
    let input = vec![b'a';scale.pick(65536,24)];
    Work::new(move || {
        t.protect_input(black_box(&input));
        t.feed(b"\r\n\x1b]133;A\x07");
        t.feed(b"next");
    })
}

fn scroll_fill(scale: Scale) -> Work {
    let n = scale.pick(1024,64);
    let bytes = vec![b'\n';n];
    Work::prepared(terminal(120,24,n),move |t| {
        *t = terminal(120,24,n);
        t.watch_lines(Some(Arc::new(|_| Vec::new())));
        t.feed(b"start\r\n");
    },move |t| {
        t.feed(&bytes);
        assert_eq!(t.history(),n+2-24);
    })
}

fn short_runs(scale: Scale, count: usize) -> Work {
    let rows = scale.pick(25_000,60);
    let mut t = terminal(80,24,rows);
    if count == 80 { t.feed(b"a a\r\n"); }
    t.feed(("a".repeat(count)+"\r\n").repeat(rows).as_bytes());
    let term = FairMutex::new(t);
    Work::new(move || {
        assert_eq!(index(&term,"a"),count*rows+usize::from(count == 80)*2);
        term.lock().clear_search();
    })
}

fn unicode_rows(scale: Scale, percent: usize) -> Work {
    let rows = scale.pick(100_000,120);
    let mut t = terminal(48,24,rows);
    let mut text = String::new();
    for i in 0..rows { text.push_str(if i%100 < percent { "界worker\r\n" } else { "worker\r\n" }); }
    t.feed(text.as_bytes());
    Work::prepared(FairMutex::new(t),|term| term.lock().clear_search(),move |term| assert_eq!(index(term,"worker"),rows))
}
