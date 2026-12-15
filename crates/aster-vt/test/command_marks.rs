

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
