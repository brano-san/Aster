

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
