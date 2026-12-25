use super::*;
use aster_proto::ssh::InteractivePrompt;

#[test]
fn a_bound_password_paste_cannot_move_to_the_next_prompt() {
    let mut a = App::new(crate::config::Config::default(), vec![crate::profile::Profile::new("local:a", "A", "a.exe", &[])], true, None, std::sync::Arc::new(|| {}));
    a.open_default_tab();
    let pane = a.focused_pane().unwrap();
    let challenge = InteractiveChallenge { id: 9, name: String::new(), instructions: String::new(),
        prompts: vec![InteractivePrompt { label: "Password".into(), echo: false }, InteractivePrompt { label: "Name".into(), echo: true }], remember: None };
    a.ssh_auth.insert(pane, Panel::new(challenge, Instant::now()));
    for advance in [false, true] {
        a.ssh_auth_key(Key::Char('V'), Mods { ctrl: true, ..Mods::NONE });
        let target = a.bind_paste(Some(crate::input::PasteTarget::Vault(a.vault_input_id))).unwrap();
        if advance { a.ssh_auth_key(Key::Tab, Mods::NONE); }
        a.on_event(crate::input::Event::ClipboardText { request: u64::MAX, text: "ignored".into() });
        a.on_event(target.event("secret".into()));
    }
    assert_eq!(a.ssh_auth[&pane].display(0), "••••••");
    assert!(a.ssh_auth[&pane].display(1).is_empty());
}

#[test]
fn interactive_panel_masks_password_and_resets_for_the_next_round() {
    let challenge = InteractiveChallenge { id: 2, name: "Sign in".into(), instructions: "Go to https://example.test/device before continuing".into(),
        prompts: vec![InteractivePrompt { label: "Name".into(), echo: true }, InteractivePrompt { label: "Password".into(), echo: false }], remember: Some(1) };
    let mut panel = Panel::new(challenge.clone(), Instant::now());
    assert!(panel.rows.iter().any(|row| matches!(row, Row::Link(url) if url == "https://example.test/device")));
    panel.insert("ann");
    panel.step(false, 5);
    panel.insert("secret");
    assert_eq!(panel.display(0), "ann");
    assert_eq!(panel.display(1), "••••••");
    panel.remember = true;
    let answer = panel.answer(true);
    assert!(panel.pending && answer.remember);
    assert!(!format!("{answer:?}").contains("secret"));
    assert_eq!(answer.answers.unwrap(), ["ann", "secret"]);
    let mut next = Panel::new(InteractiveChallenge { id: 3, remember: None, ..challenge }, Instant::now());
    assert!(!next.pending && !next.remember);
    assert!(next.display(0).is_empty());
    let cancel = next.answer(false);
    assert_eq!((cancel.id, cancel.answers), (3, None));
}

#[test]
fn a_challenge_does_not_take_text_meant_for_the_shell_but_the_next_round_listens_at_once() {
    use aster_proto::ssh::SshEvent;
    let challenge = |id| InteractiveChallenge { id, name: String::new(), instructions: String::new(),
        prompts: vec![InteractivePrompt { label: "Name".into(), echo: true }], remember: None };
    let mut a = crate::support::ready(crate::config::Config::default());
    let pane = a.focused_pane().unwrap();
    a.ssh_event(pane, SshEvent::Challenge(challenge(1)));
    crate::support::typed(&mut a, "ls");
    crate::support::press(&mut a, Key::Enter, Mods::NONE);
    assert!(a.ssh_auth[&pane].display(0).is_empty() && !a.ssh_auth[&pane].pending);
    crate::support::settle(&mut a);
    crate::support::typed(&mut a, "ann");
    crate::support::press(&mut a, Key::Enter, Mods::NONE);
    assert!(a.ssh_auth[&pane].pending);
    a.ssh_event(pane, SshEvent::Challenge(challenge(2)));
    crate::support::typed(&mut a, "42");
    assert_eq!(a.ssh_auth[&pane].display(0), "42");
}

#[test]
fn a_challenge_in_another_pane_does_not_pause_the_focused_one() {
    let mut a = crate::support::ready(crate::config::Config::default());
    let pane = a.focused_pane().unwrap();
    a.open_default_tab();
    let shell = a.focused_pane().unwrap();
    a.panes.get_mut(&shell).unwrap().pending = None;
    a.take_effects();
    a.ssh_event(pane, aster_proto::ssh::SshEvent::Challenge(InteractiveChallenge { id: 1, name: String::new(), instructions: String::new(),
        prompts: vec![InteractivePrompt { label: "Name".into(), echo: true }], remember: None }));
    crate::support::typed(&mut a, "ls");
    assert_eq!(a.take_effects().iter().filter(|e| matches!(e, Effect::Write { pane, .. } if *pane == shell)).count(), 2);
}

#[test]
fn a_challenge_tells_that_early_text_was_ignored() {
    use crate::pointer::Owner;
    let mut a = crate::support::ready(crate::config::Config::default());
    let pane = a.focused_pane().unwrap();
    a.ssh_event(pane, aster_proto::ssh::SshEvent::Challenge(InteractiveChallenge { id: 1, name: String::new(), instructions: String::new(),
        prompts: vec![InteractivePrompt { label: "Password".into(), echo: false }], remember: None }));
    assert!(!a.prompt_dropped_text(Owner::Authentication));
    crate::support::typed(&mut a, "ls");
    assert!(a.prompt_dropped_text(Owner::Authentication));
    a.last_frame = Some(a.clock() + std::time::Duration::from_millis(501));
    crate::support::typed(&mut a, "key");
    assert!(!a.prompt_dropped_text(Owner::Authentication));
    assert_eq!(a.ssh_auth[&pane].display(0).chars().count(), 3);
}

#[test]
fn the_sign_in_link_opens_from_the_keyboard_without_sending_an_answer() {
    use aster_proto::ssh::SshEvent;
    let url = "https://example.test/device";
    let challenge = InteractiveChallenge { id: 4, name: String::new(), instructions: format!("Open {url}"),
        prompts: vec![InteractivePrompt { label: "Code".into(), echo: true }], remember: Some(0) };
    let mut a = crate::support::ready(crate::config::Config::default());
    let pane = a.focused_pane().unwrap();
    a.ssh_event(pane, SshEvent::Challenge(challenge));
    crate::support::settle(&mut a);
    crate::support::typed(&mut a, "42");
    a.take_effects();
    let mut stops = Vec::new();
    for _ in 0..3 {
        crate::support::press(&mut a, Key::Tab, Mods::NONE);
        stops.push(a.ssh_auth[&pane].focus);
        if a.ssh_auth[&pane].focused_link().is_some() {
            crate::support::typed(&mut a, "x");
            crate::support::press(&mut a, Key::Enter, Mods::NONE);
        }
    }
    let link = a.ssh_auth[&pane].rows.iter().position(|row| matches!(row, Row::Link(_))).unwrap();
    assert_eq!(stops, [Focus::Remember, Focus::Link(link), Focus::Prompt(0)]);
    let effects = a.take_effects();
    assert_eq!(effects.iter().filter(|e| matches!(e, Effect::Open(target) if target == url)).count(), 1);
    assert!(!effects.iter().any(|e| matches!(e, Effect::SshInteractive { .. })));
    assert!(!a.ssh_auth[&pane].pending);
    assert_eq!(a.ssh_auth[&pane].display(0), "42");
}

#[test]
fn long_instructions_scroll_from_the_keyboard() {
    use aster_proto::ssh::SshEvent;
    let instructions = (0..60).map(|i| format!("Line {i}")).collect::<Vec<_>>().join("\n");
    let mut a = crate::support::ready(crate::config::Config::default());
    let pane = a.focused_pane().unwrap();
    a.layout = a.tabs[0].root.layout(a.chrome.content, a.ui());
    a.ssh_event(pane, SshEvent::Challenge(InteractiveChallenge { id: 5, name: String::new(), instructions, prompts: Vec::new(), remember: None }));
    crate::support::settle(&mut a);
    crate::support::press(&mut a, Key::PageDown, Mods::NONE);
    let down = a.ssh_auth[&pane].scroll;
    assert!(down > 0);
    crate::support::press(&mut a, Key::PageUp, Mods::NONE);
    assert_eq!(a.ssh_auth[&pane].scroll, 0);
}
