use super::*;
use random::Random;
use tests::grid;
use std::sync::Mutex;
use std::time::Instant;

#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq)]
enum Op { Out(Vec<u8>), Resize(Size), Scroll(i32), ClearDisplay(bool), ClearHistory, Limit(usize) }

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind { Plain, Marks, Images, Hostile, Uploads }

#[derive(Clone, Debug)]
struct Case { size: Size, scrollback: usize, archive: bool, ops: Vec<Op>, seed: u64 }

type Events = Arc<Mutex<Vec<String>>>;

fn terminal(case: &Case) -> (Terminal, Events) {
    let events = Events::default();
    let sink = events.clone();
    let mut t = Terminal::new(case.size, Options { scrollback: case.scrollback, ..Options::default() }, Arc::new(move |event| {
        sink.lock().unwrap().push(match event {
            VtEvent::CommandStarted { .. } => "started".into(),
            VtEvent::CommandFinished { code, .. } => format!("finished {code:?}"),
            VtEvent::CommandRecorded(c) => format!("recorded {:?} {:?}", c.text, c.exit),
            VtEvent::Write(bytes) => format!("write {:?}", String::from_utf8_lossy(&bytes)),
            other => format!("{other:?}"),
        });
    }));
    t.set_cell_pixels(8, 16);
    t.configure_images(true, 4);
    t.record_completed_commands(true);
    if case.archive { t.archive_limit(4); }
    (t, events)
}

fn random_size(random: &mut Random) -> Size { Size::new(2 + random.below(14), 1 + random.below(9)) }

fn piece(random: &mut Random, size: Size, kind: Kind) -> Vec<u8> {
    let words = ["a", "ab", "aab", "xyz", "b ", " ", "ab\r\n", "\r\n", "\r\n", "\n", "\r", "\t", "\x08", "界", "界b", "a界", "é", "e\u{301}", "\u{1f44d}\u{1f3fd}", "\u{200d}", "\u{1f1e6}", "\u{85}"];
    let modes = ["\x1b[?6h", "\x1b[?6l", "\x1b[?7l", "\x1b[?7h", "\x1b[4h", "\x1b[4l", "\x1b[?1049h", "\x1b[?1049l", "\x1b[?1049l", "\x1b[?47h", "\x1b[?47l", "\x1b[?2027h", "\x1b[?2027l", "\x1b[r", "\x1b[?7h\x1b[4l", "\x1b[?25l", "\x1b[?25h", "\x1b[?2027;1049h", "\x1b[?1049;2027l"];
    let marks = ["\x1b]133;A\x07", "\x1b]133;A;redraw=1\x1b\\", "\x1b]133;B\x07", "\x1b]133;C\x07", "\x1b]133;D;1\x07", "\x1b]133;D;0\x1b\\", "\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n\x1b]133;C\x07out\r\n\x1b]133;D;0\x07", "\r\n\x1b]133;D\x07"];
    let simple = ["\x1b7", "\x1b8", "\x1bM", "\x1bD", "\x1bE", "\x1b#8", "\x1b[41m", "\x1b[m", "\x1b[1m", "\x1b[c", "\x1b[6n", "\x1b[>q", "\x1b[?2027$p", "\x1b[18t", "\x07", "\x1b[>1u", "\x1b[<u", "\x1b[?u", "\x1bH", "\x1b[3g"];
    let osc = ["\x1b]2;title\x07", "\x1b]0;two\x1b\\", "\x1b]7;file://h/tmp/a\x07", "\x1b]9;4;1;50\x07", "\x1b]9;4;3\x1b\\", "\x1b]777;aster-status;waiting;x\x07", "\x1b]8;;http://x/\x07l\x1b]8;;\x07", "\x1b]1337;SetUserVar=a=YWI=\x07", "\x1b]9;hello\x07", "\x1b]10;?\x07", "\x1b]4;1;rgb:11/22/33\x07", "\x1b]52;c;YWI=\x07", "\x1bP+q524742\x1b\\", "\x1b]99;i=1;hi\x1b\\"];
    let images = ["\x1bPq#0;2;0;0;0#0~\x1b\\", "\x1bPq#0;2;0;0;0#0~~~~~~~~~~~~-~-~-~\x1b\\", "\x1b_Ga=T,f=24,s=1,v=1,i=1;AQID\x1b\\", "\x1b_Ga=T,f=24,s=1,v=1,i=2,c=3,r=4,C=1;AQID\x1b\\", "\x1b_Ga=t,f=24,s=1,v=1,i=3;AQID\x1b\\", "\x1b_Ga=p,i=3,p=1,c=2,r=2\x1b\\", "\x1b_Ga=p,i=3,p=2,r=3,C=1\x1b\\", "\x1b_Ga=d\x1b\\", "\x1b_Ga=d,d=I,i=1\x1b\\", "\x1b_Ga=d,d=c\x1b\\", "\x1b_Ga=q,f=24,s=1,v=1,i=9;AQID\x1b\\", "\x1b_Ga=T,f=24,s=1,v=1,i=4,m=1;AQ\x1b\\", "\x1b_Gm=0;ID\x1b\\", "\x1b[?1;1S", "\x1b[?2;1S", "\x1b]1337;File=inline=1:iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==\x07"];
    let uploads = ["\x1b_Ga=T,f=24,s=1,v=1,i=4,m=1;AQ\x1b\\", "\x1b_Ga=T,f=24,s=1,v=1,i=4,m=1;AQ\x1b\\", "\x1b_Gm=0;ID\x1b\\", "\x1b_Ga=T,f=24,s=1,v=1,i=5;AQID\x1b\\", "\x1b]9;4;1;50\x07", "\x1b]9;4;0\x07", "\x1bc", "\x1b[?1049h", "\x1b[?1049l", "\x1b[?2027;1049l", "\x1b]133;A\x07"];
    let broken = ["\x1b", "\x1b[", "\x1b]", "\x1bP", "\x1b_", "\x1b_G", "\x1b]133;", "\x1b]2;abc", "\x18", "\x1a", "\x1b\\", "\x1b[?", "\x1b[?2026", "\x1bPq", "\x1b]1337;File=", "\x1b[1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1;1H", "\x1b[99999999999999999999A", "\x1b[65535B", "\x1b[65535P", "\x1b[65535@", "\x1b[65535S", "\x1b[65535T", "\x1b[65535L", "\x1b[65535M", "\x1b[65535I", "\x1b[65535Z", "\x1b[65535X", "\x1b[65535;65535H", "\x1b[0;0H", "\x1b[0;0r", "\x1b[5;2r", "\x1b^pm\x1b\\", "\x1bXsos\x1b\\", "\x7f", "\0"];
    let [row, col, count] = [size.rows, size.cols, 5].map(|limit| 1 + random.below(limit));
    let text: String = match random.below(80) {
        20..=35 if kind == Kind::Uploads => (*random.pick(&uploads)).into(),
        0..=35 => (0..1 + random.below(4)).map(|_| *random.pick(&words)).collect(),
        36..=38 => random.pick(&words).repeat(1 + random.below(size.cols * 2)),
        39..=42 => format!("\x1b[{row};{col}H"),
        43..=52 => format!("\x1b[{count}{}", random.pick(&["@", "P", "X", "L", "M", "S", "T", "b", "A", "B", "C", "D", "I", "Z", "E", "F", "G", "d"])),
        53..=55 => format!("\x1b[{}{}", random.below(3), random.pick(&["J", "K"])),
        56 => format!("\x1b[{row};{}r", row + random.below(size.rows)),
        57..=59 => (*random.pick(&modes)).into(),
        60 => (*random.pick(&osc)).into(),
        61 if random.below(8) == 0 => (*random.pick(&["\x1bc", "\x1b[3J", "\x1b[?3h"])).into(),
        62..=70 => match kind { Kind::Marks => *random.pick(&marks), Kind::Images => *random.pick(&images), Kind::Hostile => *random.pick(&broken), Kind::Uploads => *random.pick(&uploads), Kind::Plain => *random.pick(&words) }.into(),
        71..=74 if kind == Kind::Hostile => return (0..1 + random.below(3)).map(|_| match random.below(4) { 0 => 0x1b, 1 => random.below(256) as u8, 2 => 0x80 + random.below(0x40) as u8, _ => *random.pick(b"[]P_;?0123\\\x07mhl") }).collect(),
        71 => (*random.pick(&marks)).into(),
        72 => (*random.pick(&images)).into(),
        _ => (*random.pick(&simple)).into(),
    };
    text.into_bytes()
}

fn case(random: &mut Random, kind: Kind, steps: usize, disturb: bool) -> Case {
    let size = random_size(random);
    let scrollback = *random.pick(&[0, 1, 4, 300]);
    let ops = (0..steps).map(|_| match random.below(if disturb { 20 } else { 14 }) {
        0..=13 => Op::Out(piece(random, size, kind)),
        14..=15 => Op::Resize(random_size(random)),
        16 => Op::Scroll(random.below(9) as i32 - 3),
        17 if random.below(3) == 0 => Op::ClearDisplay(random.below(2) == 0),
        18 if random.below(3) == 0 => Op::ClearHistory,
        19 if random.below(3) == 0 => Op::Limit(random.below(12)),
        _ => Op::Out(piece(random, size, kind)),
    }).collect();
    Case { size, scrollback, archive: random.below(4) == 0, ops, seed: random.below(1 << 30) as u64 + 1 }
}

fn apply(t: &mut Terminal, op: &Op, mut feed: impl FnMut(&mut Terminal, &[u8])) {
    match op {
        Op::Out(bytes) => feed(t, bytes),
        Op::Resize(size) => t.resize(*size),
        Op::Scroll(delta) => t.scroll(Scroll::Delta(*delta)),
        Op::ClearDisplay(keep) => t.clear_display(*keep),
        Op::ClearHistory => t.clear_history(),
        Op::Limit(scrollback) => { let options = Options { scrollback: *scrollback, ..t.options().clone() }; t.set_options(options); }
    }
}

fn cells(t: &Terminal) -> Vec<String> {
    let grid = t.term.grid();
    let (top, bottom) = t.buffer_lines();
    (top..=bottom).map(|line| {
        let mut row = format!("{line}: ");
        for cell in &grid[Line(line)][..] {
            use std::fmt::Write;
            row.push(cell.c);
            let mut plain = cell.clone();
            plain.c = ' ';
            plain.extra = None;
            if plain != Cell::default() || cell.zerowidth().is_some() || cell.hyperlink().is_some() {
                write!(row, "<{:?} {:?} {:?} {:?} {:?}>", cell.fg, cell.bg, cell.flags, cell.zerowidth(), cell.hyperlink().map(|l| l.uri().to_owned())).unwrap();
            }
        }
        row
    }).collect()
}

fn state(t: &Terminal, input: bool) -> Vec<String> {
    let mut out = cells(t);
    let grid = t.term.grid();
    out.push(format!("cursor {:?} {} saved {:?} {}", grid.cursor.point, grid.cursor.input_needs_wrap, grid.saved_cursor.point, grid.saved_cursor.input_needs_wrap));
    out.push(format!("template {:?} {:?} {:?}", grid.cursor.template.fg, grid.cursor.template.bg, grid.cursor.template.flags));
    out.push(format!("mode {:?} view {} region {:?} size {:?} history {}", t.mode(), t.display_offset(), t.scroll_region, t.size(), t.history()));
    out.push(format!("title {:?} cwd {:?} vars {:?} state {:?} progress {:?}", t.title, t.cwd, t.user_vars, t.program_state(), t.progress()));
    out.push(format!("coordinates {:?}", t.history_coordinates.1));
    out.extend(command_marks::tests::dump(t, input));
    out.extend(graphics::tests::dump(t));
    out
}

fn difference(name: &str, a: &[String], b: &[String]) -> Result<(), String> {
    if a == b { return Ok(()); }
    let mut text = format!("{name}\n");
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (a.get(i), b.get(i));
        if x != y { text.push_str(&format!("  - {x:?}\n  + {y:?}\n")); }
    }
    Err(text)
}

thread_local! { static WATCH: std::cell::RefCell<Option<std::sync::mpsc::Sender<Option<String>>>> = const { std::cell::RefCell::new(None) }; }

fn watched(text: Option<String>) {
    WATCH.with_borrow_mut(|tx| {
        let tx = tx.get_or_insert_with(|| {
            let (tx, rx) = std::sync::mpsc::channel::<Option<String>>();
            std::thread::spawn(move || {
                let mut current: Option<String> = None;
                loop {
                    match rx.recv_timeout(std::time::Duration::from_secs(8)) {
                        Ok(next) => current = next,
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                        Err(_) => if let Some(text) = &current { eprintln!("HANG {text}"); std::process::exit(9); },
                    }
                }
            });
            tx
        });
        let _ = tx.send(text);
    });
}

fn run(case: &Case, check: fn(&Case) -> Result<(), String>) -> Result<(), String> {
    watched(Some(format!("{case:?}")));
    let result = guarded(case, check);
    watched(None);
    result
}

fn guarded(case: &Case, check: fn(&Case) -> Result<(), String>) -> Result<(), String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check(case))).unwrap_or_else(|e| {
        Err(format!("panic {}", e.downcast_ref::<String>().map(String::as_str).or_else(|| e.downcast_ref::<&str>().copied()).unwrap_or("?")))
    })
}

fn shrink(mut case: Case, check: fn(&Case) -> Result<(), String>) -> Case {
    let mut size = case.ops.len();
    while size > 0 {
        let mut at = 0;
        let mut removed = false;
        while at < case.ops.len() {
            let mut next = case.clone();
            next.ops.drain(at..(at + size).min(case.ops.len()));
            if run(&next, check).is_err() { case = next; removed = true; } else { at += size; }
        }
        if !removed || size > 1 { size /= 2; }
    }
    let mut again = true;
    while again {
        again = false;
        for i in 0..case.ops.len() {
            let Op::Out(bytes) = &case.ops[i] else { continue };
            for at in 0..bytes.len() {
                let mut next = case.clone();
                let Op::Out(bytes) = &mut next.ops[i] else { unreachable!() };
                bytes.remove(at);
                if run(&next, check).is_err() { case = next; again = true; break; }
            }
            if again { break; }
        }
        for change in [|c: &mut Case| c.size.rows -= 1, |c: &mut Case| c.size.cols -= 1, |c: &mut Case| c.scrollback /= 2, |c: &mut Case| c.archive = false] {
            let mut next = case.clone();
            change(&mut next);
            if next.size.rows == 0 || next.size.cols < 2 || (next.size, next.scrollback, next.archive) == (case.size, case.scrollback, case.archive) { continue; }
            if run(&next, check).is_err() { case = next; again = true; }
        }
    }
    case
}

const CASES: u64 = 150;

fn explore(name: &str, kinds: &[Kind], disturb: bool, check: fn(&Case) -> Result<(), String>) {
    let seconds = std::env::var("ASTER_MODEL_SECONDS").ok().map(|s| s.parse::<u64>().unwrap());
    let first = std::env::var("ASTER_MODEL_FIRST").map_or(1, |s| s.parse::<u64>().unwrap());
    let start = Instant::now();
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let mut found: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let mut seed = first;
    while found.len() < 6 && seconds.map_or(seed < first + CASES, |limit| start.elapsed().as_secs() < limit) {
        let mut random = Random::new(seed);
        let kind = *random.pick(kinds);
        let case = case(&mut random, kind, 40, disturb);
        if let Err(error) = run(&case, check) {
            let small = shrink(case, check);
            let text = run(&small, check).err().unwrap_or(error);
            let ops: Vec<String> = small.ops.iter().map(|op| match op { Op::Out(b) => format!("{:?}", b.escape_ascii().to_string()), other => format!("{other:?}") }).collect();
            let key: String = text.lines().next().unwrap().chars().filter(|c| !c.is_ascii_digit()).take(70).collect::<String>() + &ops.len().to_string();
            let entry = found.entry(key).or_insert_with(|| (0, format!("seed {seed} {:?} scrollback {} archive {} split {}\n  {}\n{text}", small.size, small.scrollback, small.archive, small.seed, ops.join("\n  "))));
            entry.0 += 1;
        }
        seed += 1;
    }
    std::panic::set_hook(hook);
    println!("{name}: seeds {first}..{seed}");
    for (key, (count, text)) in &found { println!("=== {name} [{count}x] {key}\n{text}"); }
    assert!(found.is_empty(), "{name}");
}

use std::collections::BTreeMap;

fn whole(t: &mut Terminal, bytes: &[u8], at: Instant) { t.feed_timed(bytes, false, || at); }

fn split_reads(case: &Case) -> Result<(), String> {
    let at = Instant::now();
    let mut random = Random::new(case.seed);
    let mut views: Vec<(&str, Terminal, Events)> = ["whole", "bytes", "split"].iter().map(|name| { let (t, e) = terminal(case); (*name, t, e) }).collect();
    let (shared, shared_events) = terminal(case);
    let shared = FairMutex::new(shared);
    for (index, op) in case.ops.iter().enumerate() {
        for (name, t, _) in &mut views {
            let mut step = random.clone();
            apply(t, op, |t, bytes| match *name {
                "whole" => whole(t, bytes, at),
                "bytes" => for b in bytes { whole(t, std::slice::from_ref(b), at); },
                _ => {
                    let mut rest = bytes;
                    while !rest.is_empty() { let n = (1 + step.below(6)).min(rest.len()); whole(t, &rest[..n], at); rest = &rest[n..]; }
                }
            });
        }
        if let Op::Out(bytes) = op { graphics::tests::feed_frozen(&shared, bytes, at); } else { apply(&mut shared.lock(), op, |_, _| {}); }
        random.below(2);
        let expected = state(&views[0].1, false);
        for (name, t, _) in &views[1..] { difference(&format!("{name} differs"), &expected, &state(t, false)).map_err(|e| format!("{e}  after op {index}"))?; }
        difference("shared differs", &expected, &state(&shared.lock(), false)).map_err(|e| format!("{e}  after op {index}"))?;
        for (_, t, _) in &mut views { command_marks::tests::consistent(t); grid::check(t); }
        let events = views[0].2.lock().unwrap().clone();
        for (name, _, e) in &views[1..] { difference(&format!("{name} events"), &events, &e.lock().unwrap())?; }
        difference("shared events", &events, &shared_events.lock().unwrap())?;
    }
    Ok(())
}

#[test]
fn split_reads_agree() { explore("split", &[Kind::Plain, Kind::Marks, Kind::Images, Kind::Hostile], true, split_reads); }

fn unfinished(bytes: &[u8]) -> bool {
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] != 0x1b { at += 1; continue; }
        let Some(&kind) = bytes.get(at + 1) else { return true };
        let rest = &bytes[at + 2..];
        let used = match kind {
            b'[' => rest.iter().position(|b| (0x40..0x7f).contains(b)).map(|n| n + 1),
            b']' | b'P' | b'_' | b'^' | b'X' => (0..rest.len()).find_map(|n| if kind == b']' && rest[n] == 7 { Some(n + 1) } else if rest[n..].starts_with(b"\x1b\\") { Some(n + 2) } else { None }),
            b' '..=b'/' => (!rest.is_empty()).then_some(1),
            _ => Some(0),
        };
        let Some(used) = used else { return true };
        at += 2 + used;
    }
    false
}

fn synchronized(case: &Case) -> Result<(), String> {
    if case.ops.iter().any(|op| matches!(op, Op::Out(b) if unfinished(b))) { return Ok(()); }
    let at = Instant::now();
    let mut random = Random::new(case.seed);
    let (mut plain, plain_events) = terminal(case);
    let (mut held, held_events) = terminal(case);
    let (mut split, split_events) = terminal(case);
    let (shared, shared_events) = terminal(case);
    let shared = FairMutex::new(shared);
    let mut open = false;
    let mut step = Random::new(case.seed + 1);
    let mut put = |t: &mut Terminal, split: &mut Terminal, bytes: &[u8]| {
        whole(t, bytes, at);
        graphics::tests::feed_frozen(&shared, bytes, at);
        let mut rest = bytes;
        while !rest.is_empty() { let n = (1 + step.below(9)).min(rest.len()); whole(split, &rest[..n], at); rest = &rest[n..]; }
    };
    for (index, op) in case.ops.iter().enumerate() {
        let toggle = random.below(4) == 0;
        if let Op::Out(bytes) = op {
            if toggle { put(&mut held, &mut split, if open { b"\x1b[?2026l" } else { b"\x1b[?2026h" }); open = !open; }
            whole(&mut plain, bytes, at);
            put(&mut held, &mut split, bytes);
        } else {
            if open { put(&mut held, &mut split, b"\x1b[?2026l"); open = false; }
            apply(&mut plain, op, |_, _| {});
            apply(&mut held, op, |_, _| {});
            apply(&mut split, op, |_, _| {});
            apply(&mut shared.lock(), op, |_, _| {});
        }
        if open && index + 1 == case.ops.len() { put(&mut held, &mut split, b"\x1b[?2026l"); open = false; }
        if !open {
            let expected = state(&plain, false);
            difference("held differs", &expected, &state(&held, false)).map_err(|e| format!("{e}  after op {index}"))?;
            difference("split held differs", &expected, &state(&split, false)).map_err(|e| format!("{e}  after op {index}"))?;
            difference("shared held differs", &expected, &state(&shared.lock(), false)).map_err(|e| format!("{e}  after op {index}"))?;
            let sorted = |events: &Events| { let mut list = events.lock().unwrap().clone(); list.sort_by_key(|e| e.starts_with("write \"\\u{1b}P") || e.starts_with("Notify") || e.starts_with("ProgramWaiting") || e.starts_with("Close")); list };
            difference("held events", &sorted(&plain_events), &sorted(&held_events))?;
            difference("split held events", &sorted(&plain_events), &sorted(&split_events))?;
            difference("shared held events", &sorted(&plain_events), &sorted(&shared_events))?;
        }
    }
    Ok(())
}

#[test]
fn synchronized_updates_agree() { explore("sync", &[Kind::Plain, Kind::Marks, Kind::Images, Kind::Uploads, Kind::Uploads], true, synchronized); }

fn protected(case: &Case) -> Result<(), String> {
    let at = Instant::now();
    let mut random = Random::new(case.seed);
    let secrets: [&[u8]; 4] = [b"abcxyzab", b"xyzxyz", b"ab", b"aabaab"];
    let (mut a, _) = terminal(case);
    let (mut b, _) = terminal(case);
    let mut logs = [Vec::new(), Vec::new()];
    for op in &case.ops {
        if random.below(6) == 0 {
            let secret = *random.pick(&secrets);
            a.protect_input(secret);
            b.protect_input(secret);
        }
        let Op::Out(bytes) = op else { continue };
        let echo: Vec<u8> = if random.below(3) == 0 { [bytes.as_slice(), *random.pick(&secrets)].concat() } else { bytes.clone() };
        logs[0].extend_from_slice(&a.feed_timed(&echo, false, || at));
        let mut rest = &echo[..];
        while !rest.is_empty() { let n = (1 + random.below(6)).min(rest.len()); let part = b.feed_timed(&rest[..n], false, || at).into_owned(); logs[1].extend(part); rest = &rest[n..]; }
        let [x, y] = [&a, &b].map(|t| { let mut s = state(t, false); s.retain(|line| !line.starts_with("running ") && !line.starts_with("command ")); s.push(t.buffer_text()); s.push(t.protected_buffer_text()); s });
        difference("protected", &x, &y)?;
        if logs[0] != logs[1] { return Err(format!("diagnostic\n {:?}\n {:?}", String::from_utf8_lossy(&logs[0]), String::from_utf8_lossy(&logs[1]))); }
    }
    Ok(())
}

#[test]
fn protected_output_agrees_across_reads() { explore("protected", &[Kind::Plain, Kind::Marks], false, protected); }

fn histories(case: &Case) -> Result<(), String> {
    if case.size.rows < 2 { return Ok(()); }
    let at = Instant::now();
    let (mut full, _) = terminal(&Case { scrollback: 100_000, archive: false, ..case.clone() });
    let (mut t, _) = terminal(&Case { archive: true, ..case.clone() });
    full.configure_images(false, 0);
    t.configure_images(false, 0);
    for (index, op) in case.ops.iter().enumerate() {
        let Op::Out(bytes) = op else { continue };
        if bytes.windows(2).any(|w| w == b"\x1bc" || w == b"2J") || bytes.windows(3).any(|w| w == b"[3J") { continue; }
        whole(&mut full, bytes, at);
        whole(&mut t, bytes, at);
        if t.mode().contains(TermMode::ALT_SCREEN) { continue; }
        use std::io::Read;
        let mut archived = String::new();
        t.archive_snapshot().reader().read_to_string(&mut archived).unwrap();
        let rows = |t: &Terminal| { let (top, bottom) = t.buffer_lines(); let mut s = String::new(); for row in top..=bottom { let line = &t.term.grid()[Line(row)]; for c in &line[..][..line.line_length().0] { command_marks::append_cell(&mut s, c); } if !line[t.term.last_column()].flags.contains(Flags::WRAPLINE) { s.push('\n'); } } s };
        let joined = archived.clone() + &rows(&t);
        let expected = rows(&full);
        if joined.replace(' ', "") != expected.replace(' ', "") { return Err(format!("archive at op {index}\n {expected:?}\n {joined:?}")); }
        let (epoch, scrolled) = (t.history_coordinates().1, full.history_coordinates().1);
        if epoch != scrolled { return Err(format!("scrolled {epoch} {scrolled}")); }
        let ids = |t: &Terminal| t.command_history().into_iter().map(|c| (c.id, c.command, c.preview, t.command_output(c.id))).collect::<Vec<_>>();
        let all = ids(&full);
        for item in ids(&t) { if !all.iter().any(|full| full.0 == item.0 && full.2 == item.2 && full.3 == item.3 && (item.1.is_empty() || full.1.ends_with(&*item.1))) { return Err(format!("command at op {index} {item:?} {all:?}")); } }
    }
    Ok(())
}

#[test]
fn archive_and_history_join_to_the_full_buffer() {
    explore("archive", &[Kind::Plain, Kind::Marks], false, histories); }

fn searched(case: &Case) -> Result<(), String> {
    use search::{Search, SearchOptions, VisibleMatch};
    use std::sync::atomic::AtomicBool;
    let at = Instant::now();
    let mut random = Random::new(case.seed);
    let queries = [("a", false, false), ("ab", false, false), ("aab", false, false), ("b界", false, false), ("é", false, false), ("a+b", true, false), ("ab", false, true), ("out", false, false), ("t", false, false), ("xyz", false, false)];
    let (t, _) = terminal(case);
    let shared = FairMutex::new(t);
    let mut query = *random.pick(&queries);
    let mut command = None;
    for (index, op) in case.ops.iter().enumerate() {
        let restart = index == 0 || random.below(5) == 0;
        if restart {
            query = *random.pick(&queries);
            let ids: Vec<u64> = shared.lock().command_history().iter().map(|c| c.id).collect();
            command = (random.below(3) == 0 && !ids.is_empty()).then(|| *random.pick(&ids));
        }
        let options = SearchOptions { regex: query.1, whole_word: query.2, case_sensitive: false };
        { let t = shared.lock(); watched(Some(format!("seed-op {index} restart {restart} {query:?} {command:?} bounds {:?}\n{}", command.and_then(|id| t.search_command_bounds(id)), cells(&t).join("\n")))); }
        if restart {
            if command.is_none() && random.below(2) == 0 { shared.lock().set_search(query.0, options).unwrap(); }
            else { search_index::run_scoped(&shared, query.0, options, &AtomicBool::new(false), command, |_| {}); }
        }
        let mut t = shared.lock();
        apply(&mut t, op, |t, bytes| whole(t, bytes, at));
        watched(Some(format!("after-op {index} {op:?} {query:?} {command:?} bounds {:?}\n{}", command.and_then(|id| t.search_command_bounds(id)), cells(&t).join("\n"))));
        if random.below(4) == 0 { t.search_step(random.below(2) == 0); }
        t.search_status();
        let mut full = Search::for_query(search::compile(query.0, options).unwrap(), query.0, options);
        if let Some(id) = command {
            let Some(bounds) = t.search_command_bounds(id) else { continue };
            full.command = Some(id);
            full.set_scope(Some(bounds));
        }
        full.refresh(&t.term);
        let all = |search: &Search| -> Vec<VisibleMatch> { let mut found = search.visible(t.history(), t.history() + t.size().rows, t.size().cols); for hit in &mut found { hit.current = false; } found };
        let Some(live) = t.search.as_ref() else { continue };
        if all(live) != all(&full) { return Err(format!("search {query:?} {command:?} at op {index}\n  {:?}\n  {:?}\n{}", all(live), all(&full), cells(&t).join("\n"))); }
        if live.status().count != full.status().count { return Err(format!("count {query:?} at op {index} {} {}", live.status().count, full.status().count)); }
    }
    Ok(())
}

#[test]
fn searches_survive_resizes_and_eviction() { explore("search", &[Kind::Plain, Kind::Marks], true, searched); }

fn replays(case: &Case) -> Result<(), String> {
    let at = Instant::now();
    let mut t = Terminal::new(case.size, Options { scrollback: case.scrollback, ..Options::default() }, Arc::new(|_| {}));
    if !t.enable_fixture_recording() { return Err("recording refused".into()); }
    for op in &case.ops { apply(&mut t, op, |t, bytes| whole(t, bytes, at)); }
    let fixture = t.capture_fixture().map_err(|e| format!("capture {e:?}"))?;
    let saved = fixture::Fixture::from_json(&fixture.to_json().map_err(|e| format!("write {e:?}"))?).map_err(|e| format!("read {e:?}"))?;
    let copy = saved.verify_and_replay(fixture::Chunking::Captured).map_err(|e| format!("verify {e:?}\n{}", cells(&t).join("\n")))?;
    difference("replayed", &cells(&t), &cells(&copy))
}

#[test]
fn recordings_replay_to_the_same_buffer() { explore("fixture", &[Kind::Plain, Kind::Marks, Kind::Hostile], true, replays); }

fn rewound(case: &Case) -> Result<(), String> {
    let at = Instant::now();
    let (mut t, _) = terminal(case);
    whole(&mut t, b"\x1b[?1049h", at);
    for (index, op) in case.ops.iter().enumerate() {
        apply(&mut t, op, |t, bytes| whole(t, bytes, at));
        let now = at + std::time::Duration::from_secs(index as u64 + 1);
        t.sample_rewind(now);
        if !t.mode().contains(TermMode::ALT_SCREEN) { continue; }
        let Some((_, frame)) = t.rewind_frame(None, 0) else { return Err("no frame".into()) };
        let shown = |t: &Terminal| (0..t.size().rows).map(|line| { let mut row = String::new(); t.visible_row(line, |v| { row.push(v.cell.c); row.extend(v.cell.zerowidth().into_iter().flatten()); row.push_str(&format!("{:?}{:?}", v.cell.fg, v.cell.flags)); }); row }).collect::<Vec<_>>();
        if frame.size() != t.size() { return Err(format!("size at op {index}")); }
        difference("rewind", &shown(&t), &shown(&frame)).map_err(|e| format!("{e} at op {index}"))?;
        if (frame.cursor().line, frame.cursor().col) != (t.cursor().line, t.cursor().col) { return Err(format!("cursor at op {index} {:?} {:?}", t.cursor(), frame.cursor())); }
    }
    Ok(())
}

#[test]
fn rewind_shows_the_sampled_screen() { explore("rewind", &[Kind::Plain, Kind::Hostile], true, rewound); }
