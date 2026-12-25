use super::*;

fn console() -> (Console, crossbeam_channel::Receiver<Vec<u8>>, tokio::sync::mpsc::UnboundedSender<Input>) {
    let (out, shown) = crossbeam_channel::unbounded();
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    (Console::new(out, rx, (80, 24)), shown, tx)
}

fn shown(rx: &crossbeam_channel::Receiver<Vec<u8>>) -> String {
    rx.try_iter().map(|b| String::from_utf8_lossy(&b).into_owned()).collect()
}

fn block<F: std::future::Future>(f: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(f)
}

#[test]
fn a_secret_is_read_without_echo() {
    let (mut c, out, tx) = console();
    tx.send(Input::Data(b"hun".to_vec())).unwrap();
    tx.send(Input::Data(b"ter2\x7f2\r".to_vec())).unwrap();
    assert_eq!(block(c.ask("Password: ", false)).as_deref(), Some("hunter2"));
    assert_eq!(shown(&out), "Password: \r\n");
}

#[test]
fn a_visible_answer_is_echoed_and_resizes_are_remembered() {
    let (mut c, out, tx) = console();
    tx.send(Input::Resize(120, 40)).unwrap();
    tx.send(Input::Data(b"yes\r".to_vec())).unwrap();
    assert_eq!(block(c.ask("Continue? ", true)).as_deref(), Some("yes"));
    assert_eq!(shown(&out), "Continue? yes\r\n");
    assert_eq!(c.size, (120, 40));
}

#[test]
fn lines_after_the_first_answer_wait_for_the_next_question() {
    let (mut c, out, tx) = console();
    tx.send(Input::Data(b"ann\rsec".to_vec())).unwrap();
    tx.send(Input::Data(b"ret\r\nyes\r".to_vec())).unwrap();
    assert_eq!(block(c.ask("Login as: ", true)).as_deref(), Some("ann"));
    assert_eq!(block(c.ask("Password: ", false)).as_deref(), Some("secret"));
    c.forget_typed_ahead();
    tx.send(Input::Data(b"no\r".to_vec())).unwrap();
    assert_eq!(block(c.ask("Continue? ", true)).as_deref(), Some("no"));
    assert_eq!(shown(&out), "Login as: ann\r\nPassword: \r\nContinue? no\r\n");
}

#[test]
fn ctrl_c_or_closing_the_pane_cancels_the_question() {
    let (mut c, _, tx) = console();
    tx.send(Input::Data(b"ab\x03".to_vec())).unwrap();
    assert_eq!(block(c.ask("? ", true)), None);
    tx.send(Input::Close).unwrap();
    assert_eq!(block(c.ask("? ", true)), None);
    assert!(c.closed);
}

#[test]
fn printed_text_uses_terminal_line_endings() {
    assert_eq!(crlf("a\nb\r\nc"), "a\r\nb\r\nc");
}

#[test]
fn service_lines_reset_each_line_and_escape_terminal_controls() {
    let (c, out, _) = console();
    c.note("one\r\ntwo\n");
    c.warn("warning");
    c.error("bad\x1b[2J");
    assert_eq!(shown(&out), "\x1b[2mone\x1b[0m\r\n\x1b[2mtwo\x1b[0m\r\n\x1b[33mwarning\x1b[0m\r\n\x1b[31mbad[2J\x1b[0m\r\n");
}

#[test]
fn interactive_rounds_reject_stale_replies_and_keep_answers_out_of_the_terminal() {
    let (mut c, out, tx) = console();
    let (events, rx) = crossbeam_channel::unbounded();
    c.interactive = Some(events);
    for (id, echo) in [(10, true), (11, false)] {
        tx.send(Input::Interactive(InteractiveAnswer { id: id - 1, answers: Some(vec!["stale".into()]), remember: false })).unwrap();
        tx.send(Input::Interactive(InteractiveAnswer { id, answers: Some(vec!["response".into()]), remember: !echo })).unwrap();
        let round = InteractiveChallenge { id, name: "Sign in".into(), instructions: "Follow the prompts".into(),
            prompts: vec![InteractivePrompt { label: "Prompt".into(), echo }], remember: (!echo).then_some(0) };
        let result = block(c.ask_interactive(round.clone())).unwrap();
        assert_eq!(result.answers.unwrap(), ["response"]);
        assert_eq!(result.remember, !echo);
        assert_eq!(rx.try_recv().unwrap(), SshEvent::Challenge(round));
    }
    c.finish_interactive();
    assert_eq!(rx.try_recv().unwrap(), SshEvent::Finished);
    assert_eq!(shown(&out), "");
}

#[test]
fn error_formatter_only_receives_service_errors_and_warnings() {
    let (console, out, _) = console();
    let console = console.with_error_formatter(|text| format!("translated {text}"));
    console.note("note");
    console.warn("warning");
    console.error("failure\nsecond line");
    console.write(b"server output".to_vec());
    assert_eq!(shown(&out), "\x1b[2mnote\x1b[0m\r\n\x1b[33mtranslated warning\x1b[0m\r\n\x1b[31mtranslated failure\x1b[0m\r\n\x1b[31mtranslated second line\x1b[0m\r\nserver output");
}

#[test]
fn cancelling_a_hidden_answer_in_one_block_never_echoes_it() {
    let (mut c, out, tx) = console();
    tx.send(Input::Data(b"test-value\x03".to_vec())).unwrap();
    assert_eq!(block(c.ask("? ", false)), None);
    assert_eq!(shown(&out), "? ^C\r\n");
}

#[test]
fn banner_truncation_closes_the_line_between_characters() {
    let (console, output, _) = console();
    let mut banners = Banners::new(&console.out, false);
    banners.show("");
    banners.show(&"🌱".repeat(20000));
    banners.show("late");
    let line = String::from_utf8(output.try_recv().unwrap()).unwrap();
    assert!(line.starts_with("\x1b[2m🌱") && line.ends_with("🌱\x1b[0m\r\n"));
    assert!(line.len() + NOTICE.len() <= 65536);
    assert_eq!(output.try_recv().unwrap(), NOTICE.as_bytes());
    assert!(output.is_empty());
    drop(console);
    assert!(output.recv().is_err());
}
