

use super::*;

#[test]
fn total_command_count_and_lookup_respect_screen_and_history_bounds() {
    let mut t = Terminal::new(Size::new(32,2),Default::default(),Arc::new(|_| {}));
    for id in 0..10_001 {
        let start = Position { row:if id == 0 { -1 } else { 0 },column:0 };
        t.marks.insert_command(id,Command {
            command:"build".into(),preview:"failed".into(),status:Some(1),
            range:start..Position { column:4,..start },input:None,
            timing:CommandTiming { started:0,duration_ms:0,cwd:None },
        });
    }
    let history = t.command_history();
    assert_eq!(history.len(),10_000);
    assert_eq!(t.command_history_len(),history.len());
    assert_eq!(history.iter().map(|c| c.command.len()+c.preview.len()).sum::<usize>(),110_000);
    let summary = t.command_summary(8888).unwrap();
    assert_eq!((summary.id,summary.command.as_str(),summary.preview.as_str(),summary.status),(8888,"build","failed",Some(1)));
    assert!(t.command_summary(0).is_none());
    assert!(t.command_summary(10_001).is_none());
    t.feed(b"\x1b[?1049h");
    assert_eq!(t.command_history_len(),0);
    assert!(t.command_summary(8888).is_none());
    t.feed(b"\x1b[?1049l");
    assert_eq!(t.command_history_len(),t.command_history().len());
}

#[test]
fn prompt_positions_budget_preserves_commands_and_current_input() {
    let mut t = Terminal::new(Size::new(120,20),crate::Options {scrollback:1000,..Default::default()},Arc::new(|_| {}));
    t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07cmd\x1b]133;C\x07out\x1b]133;D;0\x07\r\n");
    let first = t.marks.prompts.first().copied().unwrap();
    t.feed(&b"\x1b]133;A\x07x".repeat(120_000));
    let bytes = t.marks.prompts.len() * std::mem::size_of::<Position>();
    eprintln!("prompt key bytes {bytes}");
    assert!(t.marks.prompts.len() <= 3*(t.history()+20));
    assert!(t.marks.prompts.contains(&first));
    assert!(t.jump_prompt(true));
    t.feed(b"\r\n\x1b]133;A\x07$ \x1b]133;B\x07now");
    t.resize(Size::new(100,20));
    t.resize(Size::new(120,20));
    assert!(t.marks.input.is_some());
    assert!(t.jump_prompt(true));
}

#[test]
fn saved_tail_limits_labels_and_preserves_coincident_marks() {
    let mut t = Terminal::new(Size::new(32,3),Default::default(),Arc::new(|_| {}));
    t.feed(&b"\x1b]133;A\x07$ \x1b]133;B\x07run\x1b]133;C\x07out\x1b]133;D;0\x07\r\n".repeat(200));
    t.feed(b"\x1b]133;A\x07\x1b]133;C\x07\x1b]133;D;1\x07\x1b]133;C\x07\x1b]133;D;2\x07");
    let tail = t.saved_tail(2).join("\r\n");
    assert_eq!(tail.matches("133;A").count(),2);
    assert_eq!(tail.matches("133;C").count(),3);
    assert!(tail.find("aster=201,").unwrap() < tail.find("aster=202,").unwrap());
    assert!(t.saved_tail(0).is_empty());
}

#[test]
fn saved_snapshot_cleans_outside_the_lock_and_preserves_mark_order() {
    let mut t = Terminal::new(Size::new(12,5),Default::default(),Arc::new(|_| {}));
    t.feed("\x1b]133;A\x07界$ \x1b]133;B\x07run\x1b]133;C\x07out\r\n\x1b]133;D;1\x07\x1b]133;C\x07\x1b]133;D;2\x07".as_bytes());
    t.protect_input(b"hidden");
    t.feed_session_output(b"hidden\r\n");
    let clean = |_:&str| std::borrow::Cow::Borrowed("safe");
    let expected = t.saved_tail_with(4,|s| clean(s));
    let shared = crate::FairMutex::new(t);
    let snap = shared.lock().saved_tail_snapshot(4);
    let calls = std::cell::Cell::new(0);
    let lines = snap.serialize(|s| {
        assert!(shared.try_lock_unfair().is_some());
        calls.set(calls.get()+1);
        clean(s)
    });
    assert!(calls.get()>=2);
    assert_eq!(lines,expected);
    assert!(!lines.join("").contains("hidden"));
    assert!(lines.join("").contains("73616665"));
}

pub(crate) fn dump(t: &Terminal, input: bool) -> Vec<String> {
    let m = &t.marks;
    let p = |p: Position| (p.row - m.base, p.column);
    let mut out: Vec<String> = m.prompts.iter().map(|x| format!("prompt {:?}", p(*x))).collect();
    out.push(format!("input {:?} open {} redraw {:?} last {} integrated {} serial {}", m.input.map(p), m.prompt_open, m.redraw_prompt.map(p), m.last_id, m.integrated, m.prompt_serial));
    if input { out.push(format!("end {:?} right {:?}", m.input_end.map(p), m.right_prompt.map(p))); }
    if let Some(r) = &m.running { out.push(format!("running {:?} {:?} {:?} {:?}", r.input.map(p), r.output.map(p), r.command, r.oversized)); }
    for (id, c) in &m.commands { out.push(format!("command {id} {:?} {:?}..{:?} {:?} {:?} {:?}", c.input.map(p), p(c.range.start), p(c.range.end), c.command, c.preview, c.status)); }
    out.push(format!("matches {:?}", m.matches.values().map(|x| p(*x)).collect::<Vec<_>>()));
    out
}

pub(crate) fn consistent(t: &Terminal) {
    let m = &t.marks;
    let mut start = BTreeSet::new();
    let mut end = BTreeSet::new();
    let mut input = BTreeSet::new();
    let mut failures = BTreeSet::new();
    let mut bytes = 0;
    for (&id, c) in &m.commands {
        start.insert((c.range.start, id));
        end.insert((c.range.end.row, id));
        if let Some(p) = c.input { input.insert((p.row, id)); assert!(p <= c.range.start); }
        if c.status.is_some_and(|s| s != 0) { failures.insert((c.range.start, id)); }
        assert!(c.range.start <= c.range.end);
        bytes += c.bytes();
    }
    assert!(m.commands_by_start == start && m.commands_by_end == end && m.commands_by_input == input && m.failures == failures && bytes == m.command_bytes);
    assert_eq!(m.matches.len(), m.match_rows.len());
    if t.mode().contains(TermMode::ALT_SCREEN) { return; }
    let (top, bottom) = t.buffer_lines();
    let inside = |p: Position| (i64::from(top)..=i64::from(bottom)).contains(&(p.row - m.base)) && p.column <= t.size.cols;
    for p in &m.prompts { assert!(inside(*p), "prompt {:?}", (p.row - m.base, p.column)); }
    for p in m.input.iter().chain(&m.redraw_prompt) { assert!(inside(*p), "input {:?}", (p.row - m.base, p.column)); }
    for c in m.commands.values() { assert!(inside(c.range.start) && inside(c.range.end), "command {:?}", (c.range.start.row - m.base, c.range.end.row - m.base)); }
    if let Some(r) = m.running.as_ref().filter(|r| r.output.is_some()) { for p in r.input.iter().chain(&r.output) { assert!(inside(*p), "running {:?}", (p.row - m.base, p.column)); } }
}
