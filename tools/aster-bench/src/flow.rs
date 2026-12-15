use crate::gfx::Mono;
use crate::profile::{Case, Profile};
use crate::runner::Batch;
use crate::vt::screen;
use aster_core::app::{App, Effect, Shared, Wake};
use aster_core::config::Config;
use aster_core::input::{Event, Key, Mods};
use aster_core::keymap::Action;
use aster_gfx::text::Gfx;
use aster_vt::{Size, Terminal};
use std::hint::black_box;
use std::sync::{Arc, atomic::{AtomicUsize, Ordering::Relaxed}};
use std::time::{Duration, Instant};

const MIB: usize = 1024 * 1024;
const SLICE: usize = 8192;

pub fn cases() -> Vec<Case> {
    vec![
        ("flow/output_8k", |p| output(p, SLICE, true)),
        ("flow/output_64k", |p| output(p, 8 * SLICE, true)),
        ("flow/output_64k_no_progress", |p| output(p, 8 * SLICE, false)),
        ("flow/repaint_120x20", |p| repaint(p, 120, 20, true)),
        ("flow/repaint_120x40", |p| repaint(p, 120, 40, true)),
        ("flow/repaint_240x40", |p| repaint(p, 240, 40, true)),
        ("flow/repaint_120x40_same", |p| repaint(p, 120, 40, false)),
        ("flow/idle", idle),
        ("flow/panes_1", |p| panes(p, 1, false)),
        ("flow/panes_4", |p| panes(p, 4, false)),
        ("flow/panes_16", |p| panes(p, 16, false)),
        ("flow/tabs_4", |p| panes(p, 4, true)),
        ("flow/tabs_16", |p| panes(p, 16, true)),
        ("flow/history_25k", |p| history(p, 25_000, 25_000, 24)),
        ("flow/history_100k", |p| history(p, 100_000, 25_000, 24)),
        ("flow/history_1m", |p| history(p, 1_000_000, 25_000, 24)),
        ("flow/history_100k_wide", |p| history(p, 100_000, 25_000, 80)),
        ("flow/history_100k_live5k", |p| history(p, 100_000, 5_000, 24)),
    ]
}

struct Window {
    app: App,
    gfx: Gfx<Mono>,
    viewport: (u32, u32),
    term: Shared,
    wake: Wake,
    requests: Arc<AtomicUsize>,
}

impl Window {
    fn new(cols: u16, rows: u16, configure: impl FnOnce(&mut Config)) -> Self {
        let mut config = Config::default();
        config.window.columns = cols;
        config.window.rows = rows;
        configure(&mut config);
        let requests = Arc::new(AtomicUsize::new(0));
        let counter = requests.clone();
        let wake: Wake = Arc::new(move || { counter.fetch_add(1, Relaxed); });
        let (mut app, gfx, viewport) = crate::core::window(config, wake.clone());
        app.set_system_animations(false);
        let term = app.focused_terminal().unwrap();
        let mut window = Self { app, gfx, viewport, term, wake, requests };
        window.draw();
        assert_eq!(window.term.lock().size(), Size::new(cols.into(), rows.into()));
        window
    }

    fn draw(&mut self) -> Option<u32> {
        self.app.frame(&mut self.gfx, false);
        black_box(&self.gfx.dl.instances);
        self.gfx.uploads.clear();
        self.next_timer()
    }

    fn next_timer(&mut self) -> Option<u32> {
        self.app.take_effects().into_iter().filter_map(|e| match e {
            Effect::Timer(ms) => Some(ms),
            _ => None,
        }).min()
    }

    fn deliver(&self, bytes: &[u8]) {
        for slice in bytes.chunks(SLICE) {
            Terminal::feed_shared(&self.term, black_box(slice), |clean, tail| { black_box((clean, tail)); });
            (self.wake)();
        }
    }

    fn dispatch(&mut self) -> usize {
        let requests = self.requests.swap(0, Relaxed);
        assert!(requests > 0);
        self.app.woken();
        black_box(self.app.take_effects());
        requests
    }

    fn redraw(&mut self) -> bool {
        if !self.app.needs_redraw() { return false; }
        self.draw();
        true
    }

    fn fill(&mut self) {
        let content = screen(self.term.lock().size());
        self.deliver(content.as_bytes());
        self.dispatch();
        assert!(self.redraw());
    }
}

fn stream(p: &mut Profile, w: &mut Window, bytes: &[u8], burst: usize, n: usize) {
    let (mut feed, mut wake, mut frame) = (Batch::default(), Batch::default(), Batch::default());
    let (mut requests, mut dispatches, mut frames) = (0, 0, 0);
    for _ in 0..n {
        for packet in bytes.chunks(burst) {
            feed.time(|| w.deliver(packet));
            requests += wake.time(|| w.dispatch());
            dispatches += 1;
            frames += usize::from(frame.time(|| w.redraw()));
        }
    }
    assert_eq!(frames, dispatches);
    let input = bytes.len() * n;
    let total = p.stages("per_frame", [("feed", feed), ("wake", wake), ("draw", frame)], frames, input / frames);
    if bytes.len() >= 1024 {
        let per_mib = MIB as f64 / input as f64;
        p.count("requests_per_mib", requests as f64 * per_mib);
        p.count("wakes_per_mib", dispatches as f64 * per_mib);
        p.count("frames_per_mib", frames as f64 * per_mib);
        p.per_mib(total, input);
    }
}

fn output(p: &mut Profile, burst: usize, progress: bool) {
    let mut w = Window::new(120, 40, |c| c.terminal.detect_progress = progress);
    let line = b"\x1b[1;34msrc/worker.rs\x1b[0m:42:9 \x1b[1;33mwarning\x1b[0m: unused \x1b[32mvalue\x1b[0m\r\n";
    let len = p.scale.pick(8 * MIB, 8 * SLICE);
    let mut bytes = line.repeat(len / line.len());
    bytes.resize(len, b' ');
    w.deliver(&line.repeat(p.scale.pick(26_000, 50)));
    w.dispatch();
    w.draw();
    stream(p, &mut w, &bytes, burst, 1);
    if burst > SLICE && progress {
        let mut direct = Batch::default();
        direct.time(|| for chunk in bytes.chunks(SLICE) {
            black_box(w.term.lock().feed_session_output(black_box(chunk)));
        });
        p.record("direct_feed", direct, len / burst, burst);
    }
}

fn repaint(p: &mut Profile, cols: u16, rows: u16, change: bool) {
    let mut w = Window::new(cols, rows, |_| {});
    w.term.lock().feed(b"\x1b[?1049h");
    w.fill();
    let frame = screen(w.term.lock().size());
    let data = if change { frame.replace("task-1234-ok", "done-8765-up") } else { frame.clone() } + &frame;
    for _ in 0..p.samples {
        stream(p, &mut w, data.as_bytes(), frame.len(), p.scale.pick(6, 1));
    }
}

fn idle(p: &mut Profile) {
    let mut w = Window::new(120, 40, |_| {});
    w.fill();
    w.app.set_system_animations(true);
    let mut due = w.draw().unwrap();
    let mut start = Instant::now();
    let mut warm = false;
    let (mut frames, mut wakes) = (0, 0);
    let (mut timer, mut draw) = (Batch::default(), Batch::default());
    while frames < p.scale.pick(4, 1) {
        let wait = Duration::from_millis(u64::from(due) + 1);
        std::thread::sleep(wait);
        let mut next = timer.time(|| {
            w.app.on_timer();
            w.next_timer()
        });
        wakes += 1;
        assert!(wakes < 32);
        if w.app.needs_redraw() {
            next = draw.time(|| w.draw()).or(next);
            frames += 1;
        }
        due = next.unwrap();
        if !warm && frames > 0 {
            warm = true;
            (frames, wakes) = (0, 0);
            (timer, draw) = (Batch::default(), Batch::default());
            w.requests.store(0, Relaxed);
            start = Instant::now();
        }
    }
    let seconds = start.elapsed().as_secs_f64();
    p.count("frames_per_s", frames as f64 / seconds);
    p.count("wakes_per_s", wakes as f64 / seconds);
    p.count("requests_per_s", w.requests.swap(0, Relaxed) as f64 / seconds);
    p.stages("per_frame", [("timer", timer), ("draw", draw)], frames, 0);
}

fn panes(p: &mut Profile, count: usize, tabs: bool) {
    let mut w = Window::new(120, 40, |_| {});
    let mut ids = vec![w.app.cli_focused_id().unwrap()];
    if tabs {
        for _ in 1..count {
            w.app.open_default_tab();
            ids.push(w.app.cli_focused_id().unwrap());
        }
    } else {
        for depth in 0..count.ilog2() {
            for id in ids.clone() {
                assert!(w.app.cli_focus(id));
                w.app.run(if depth % 2 == 0 { Action::SplitRight } else { Action::SplitBottom });
                let next = w.app.cli_focused_id().unwrap();
                assert!(!ids.contains(&next));
                ids.push(next);
            }
        }
    }
    assert_eq!(ids.len(), count);
    assert_eq!(w.app.tab_count(), if tabs { count } else { 1 });
    w.draw();
    for &id in &ids {
        let term = w.app.terminal(id).unwrap();
        let size = term.lock().size();
        term.lock().feed(screen(size).as_bytes());
    }
    w.term = w.app.focused_terminal().unwrap();
    w.app.woken();
    w.draw();
    w.deliver(b"\rjob 42");
    w.dispatch();
    w.draw();
    type Pass = (&'static str, fn(&mut Window));
    let passes: [Pass; 4] = [
        ("steady", |w| { w.draw(); }),
        ("timer", |w| { w.app.on_timer(); black_box(w.app.take_effects()); }),
        ("accessibility", |w| { black_box(w.app.accessibility_tree()); }),
        ("checkpoint", |w| { black_box(w.app.session_checkpoint()); }),
    ];
    for _ in 0..p.samples {
        let n = p.scale.pick(24, 1);
        stream(p, &mut w, b"\rjob 42", SLICE, n);
        for (stage, pass) in passes {
            let mut batch = Batch::default();
            batch.time(|| for _ in 0..n { pass(&mut w); });
            p.record(stage, batch, n, 0);
        }
    }
    for id in ids { w.app.terminal(id).unwrap().lock().feed(b"\x1b[?25l"); }
    w.draw();
    for _ in 0..p.samples {
        let mut hidden = Batch::default();
        let n = p.scale.pick(24, 1);
        hidden.time(|| for _ in 0..n { w.draw(); });
        p.record("hidden_cursor", hidden, n, 0);
    }
}


fn history(p: &mut Profile, total: usize, live: usize, width: usize) {
    use std::io::Read;
    let archived = p.scale.pick(total - live, if total > live { 512 } else { 0 });
    let live = p.scale.pick(live, 120);
    let mut w = Window::new(120, 40, |c| {
        c.terminal.scrollback_lines = live;
        c.terminal.archive_history_mb = 128;
    });
    let mut lines = String::new();
    for i in 0..1000 {
        let row = format!("task norm {i:04} ");
        lines.push_str(&row);
        lines.push_str(&"x".repeat(width - row.len()));
        lines.push_str("\r\n");
    }
    let mut left = archived + live;
    while left > 0 {
        let n = left.min(1000);
        w.deliver(&lines.as_bytes()[..n * (width + 2)]);
        left -= n;
    }
    let row = format!("task rare 0000 {}", "x".repeat(width - 15));
    w.deliver(vec![row; 40].join("\r\n").as_bytes());
    w.dispatch();
    w.draw();
    assert_eq!(w.term.lock().history(), live);
    let snapshot = w.term.lock().archive_snapshot();
    assert_eq!(snapshot.is_empty(), archived == 0);
    if archived > 0 {
        let mut decode = Batch::default();
        let size = decode.time(|| {
            let mut reader = snapshot.reader();
            let mut buffer = [0; SLICE];
            let mut size = 0;
            loop {
                let n = reader.read(&mut buffer).unwrap();
                if n == 0 { break; }
                black_box(&buffer[..n]);
                size += n;
            }
            size
        });
        assert_eq!(size, archived * (width + 1));
        p.record("archive_decode", decode, 1, size);
        let mut top = Batch::default();
        let text = top.time(|| aster_core::archive_search::context(&snapshot, 0).unwrap());
        assert!(text.starts_with("task norm 0000"));
        p.record("archive_top", top, 1, 0);
    }
    keys(p, &mut w, "input", false);
    for (name, mods, offset) in [("page", Mods { alt: true, ..Mods::NONE }, 40), ("top", Mods { ctrl: true, ..Mods::NONE }, live)] {
        for _ in 0..p.samples {
            let (mut scroll, mut draw) = (Batch::default(), Batch::default());
            for _ in 0..p.scale.pick(8, 1) {
                w.app.run(Action::ScrollToBottom);
                w.draw();
                scroll.time(|| w.app.on_event(Event::Key { key: Key::PageUp, mods, pressed: true }));
                draw.time(|| assert!(w.redraw()));
                assert_eq!(w.term.lock().display_offset(), offset);
            }
            p.stages(name, [("scroll", scroll), ("draw", draw)], p.scale.pick(8, 1), 0);
        }
    }
    for (query, hits) in [("rare", 40), ("task", live + 40)] {
        w.app.run(Action::ScrollToBottom);
        w.draw();
        search(p, &mut w, query, hits);
        keys(p, &mut w, &format!("input_{query}"), true);
        search_snapshots(p, &w.term, query);
        if archived > 0 && query == "task" {
            assert!(w.term.lock().search_jump_to_row(0));
            w.app.search_step(true);
            assert!(w.app.take_effects().iter().any(|e| matches!(e, Effect::ReadArchive { line, .. } if *line + 1 == archived)));
        }
        w.app.close_search();
    }
    w.app.run(Action::ScrollToBottom);
    w.draw();
    let (width, height) = w.viewport;
    for _ in 0..p.samples.min(3) {
        let mut resize = Batch::default();
        resize.time(|| {
            w.app.set_viewport(width - 160, height, 1.);
            assert!(w.redraw());
        });
        let small = w.term.lock().size();
        assert_eq!(small.cols, 100);
        p.record("resize", resize, 1, 0);
        w.app.set_viewport(width, height, 1.);
        w.draw();
        let mut grid = Batch::default();
        grid.time(|| w.term.lock().resize_session(small));
        p.record("resize_grid", grid, 1, 0);
        w.term.lock().resize_session(Size::new(120, 40));
        assert_eq!(w.term.lock().history(), live);
    }
}

fn search(p: &mut Profile, w: &mut Window, query: &str, hits: usize) {
    use aster_vt::search_index::Update;
    w.app.open_search();
    for c in query.chars() { w.app.on_event(Event::Char(c)); }
    std::thread::sleep(Duration::from_millis(110));
    w.app.on_timer();
    let request = w.app.take_effects().into_iter().find_map(|e| match e {
        Effect::SearchPane(request) => Some(request),
        _ => None,
    }).unwrap();
    let mut complete = false;
    let (mut scan, mut draw) = (Batch::default(), Batch::default());
    scan.time(|| request.run(|id, update| {
        complete = update == Update::Complete;
        w.app.pane_search_update(id, update);
    }));
    assert!(complete);
    assert_eq!(w.term.lock().search_status().unwrap().count, hits);
    draw.time(|| assert!(w.redraw()));
    p.stages(&format!("search_{query}"), [("scan", scan), ("draw", draw)], 1, 0);
}

fn keys(p: &mut Profile, w: &mut Window, label: &str, search: bool) {
    let n = p.scale.pick(32, 2);
    for _ in 0..p.samples {
        let (mut key, mut draw, mut steady) = (Batch::default(), Batch::default(), Batch::default());
        for i in 0..n {
            let code = if search && i % 2 == 1 { Key::Down } else { Key::Up };
            let effects = key.time(|| {
                w.app.on_event(Event::Key { key: code, mods: Mods::NONE, pressed: true });
                w.app.take_effects()
            });
            let mut writes = effects.iter().filter_map(|e| match e {
                Effect::Write { bytes, .. } => Some(bytes.as_slice()),
                Effect::ReadArchive { .. } => panic!("expected a live match"),
                _ => None,
            });
            assert_eq!(writes.next(), (!search).then_some(b"\x1b[A".as_slice()));
            assert!(writes.next().is_none());
            draw.time(|| assert!(w.redraw()));
            steady.time(|| { w.draw(); });
        }
        p.stages(label, [("key", key), ("draw", draw)], n, 0);
        p.record(&format!("{label}/steady"), steady, n, 0);
    }
}

fn search_snapshots(p: &mut Profile, term: &Shared, query: &str) {
    let n = p.scale.pick(64, 2);
    let mut buffer = term.lock().visible_matches();
    assert_eq!(buffer.len(), 40);
    let overview = term.lock().search_overview().unwrap();
    let ruler = term.lock().search_ruler().unwrap();
    assert_eq!(overview.rows.as_slice(), ruler.index.rows.as_ref());
    for _ in 0..p.samples {
        let mut batch = Batch::default();
        batch.time(|| for _ in 0..n { black_box(term.lock().search_overview()); });
        p.record(&format!("input_{query}/overview"), batch, n, 0);
        let mut batch = Batch::default();
        batch.time(|| for _ in 0..n { black_box(term.lock().search_ruler()); });
        p.record(&format!("input_{query}/ruler"), batch, n, 0);
        let mut batch = Batch::default();
        batch.time(|| for _ in 0..n { black_box(term.lock().visible_matches()); });
        p.record(&format!("input_{query}/visible"), batch, n, 0);
        let mut batch = Batch::default();
        batch.time(|| for _ in 0..n {
            term.lock().visible_matches_into(&mut buffer);
            black_box(&buffer);
        });
        p.record(&format!("input_{query}/reuse"), batch, n, 0);
    }
}
