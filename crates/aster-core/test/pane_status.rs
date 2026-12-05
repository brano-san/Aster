use super::*;
use aster_vt::{Size, Terminal};
use std::sync::Arc;

#[test]
fn quiet_question_and_long_command_prompt_mark_need_input_until_focus() {
    let mut t = Terminal::new(Size::new(80, 5), Default::default(), Arc::new(|_| {}));
    let mut state = Status::default();
    let now = Instant::now();
    t.feed(b"Continue [y/N] ");
    state.observe(now, &t, false, true);
    state.observe(now + Duration::from_secs(2), &t, false, true);
    assert!(!state.needs_input);
    state.observe(now + Duration::from_secs(3), &t, false, true);
    assert!(state.needs_input);
    state.observe(now, &t, true, false);
    assert!(!state.needs_input);
    state.long_finished();
    t.feed(b"\r\n\x1b]133;A\x07$ ");
    state.observe(now, &t, false, true);
    assert!(state.needs_input);
    assert!(!question("saved."));
}
