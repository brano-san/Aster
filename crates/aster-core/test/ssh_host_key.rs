use super::*;
use crate::config::Config;
use crate::input::Event;
use crate::profile::Profile;
use aster_proto::ssh::SshEvent;
use std::sync::Arc;

fn app() -> (App, PaneId) {
    let mut ssh = Profile::new("ssh:box", "Box", "ssh", &[]);
    ssh.ssh = Some("me@box".into());
    let mut a = App::new(Config::default(), vec![ssh.clone()], true, None, Arc::new(|| {}));
    a.set_viewport(1000, 700, 1.0);
    a.open_tab(ssh);
    a.chrome = a.tab_chrome();
    let pane = a.focused_pane().unwrap();
    a.panes.get_mut(&pane).unwrap().pending = None;
    a.take_effects();
    (a, pane)
}

fn prompt(changed_line: Option<usize>) -> HostKeyPrompt {
    HostKeyPrompt { id: 7, host: "me@box".into(), algorithm: "ssh-ed25519".into(), fingerprint: "SHA256:abc".into(), known_hosts: "/home/me/.ssh/known_hosts".into(), changed_line, other_key: None }
}

fn key(a: &mut App, key: Key, mods: Mods) {
    a.on_event(Event::Key { key, mods, pressed: true });
}

fn answers(a: &mut App) -> Vec<HostKeyDecision> {
    a.take_effects().into_iter().filter_map(|e| if let Effect::SshHostKey { answer, .. } = e { Some(answer.decision) } else { None }).collect()
}

fn ask(a: &mut App, pane: PaneId, prompt: HostKeyPrompt) {
    a.ssh_event(pane, SshEvent::HostKey(prompt));
    crate::support::settle(a);
}

#[test]
fn enter_connects_once_by_default() {
    let (mut a, pane) = app();
    ask(&mut a, pane, prompt(None));
    assert!(a.ssh_auth_active());
    key(&mut a, Key::Enter, Mods::NONE);
    assert_eq!(answers(&mut a), [HostKeyDecision::Once]);
    assert!(a.ssh_host_keys.is_empty());
}

#[test]
fn tab_moves_to_trust_and_escape_cancels() {
    let (mut a, pane) = app();
    ask(&mut a, pane, prompt(None));
    key(&mut a, Key::Tab, Mods::NONE);
    key(&mut a, Key::Enter, Mods::NONE);
    assert_eq!(answers(&mut a), [HostKeyDecision::Trust]);
    ask(&mut a, pane, prompt(None));
    key(&mut a, Key::Escape, Mods::NONE);
    assert_eq!(answers(&mut a), [HostKeyDecision::Cancel]);
}

#[test]
fn copying_the_fingerprint_keeps_the_panel_open() {
    let (mut a, pane) = app();
    ask(&mut a, pane, prompt(None));
    key(&mut a, Key::Tab, Mods { shift: true, ..Mods::NONE });
    key(&mut a, Key::Enter, Mods::NONE);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::SetClipboard(text) if text == "SHA256:abc")));
    assert!(a.ssh_host_keys.contains_key(&pane));
}

#[test]
fn closing_the_pane_drops_the_panel() {
    let (mut a, pane) = app();
    ask(&mut a, pane, prompt(None));
    a.release_pane(pane);
    assert!(a.ssh_host_keys.is_empty());
}

#[test]
fn a_changed_key_defaults_to_cancel_and_can_replace_the_stored_key() {
    let (mut a, pane) = app();
    ask(&mut a, pane, prompt(Some(4)));
    let panel = &a.ssh_host_keys[&pane];
    assert_eq!(panel.buttons(), [Button::Copy, Button::Once, Button::Replace, Button::Cancel]);
    assert!(panel.text_after().contains("line 4"));
    key(&mut a, Key::Enter, Mods::NONE);
    assert_eq!(answers(&mut a), [HostKeyDecision::Cancel]);
    ask(&mut a, pane, prompt(Some(4)));
    key(&mut a, Key::Left, Mods::NONE);
    key(&mut a, Key::Enter, Mods::NONE);
    assert_eq!(answers(&mut a), [HostKeyDecision::Trust]);
    assert!(a.ssh_host_keys.is_empty());
}

#[test]
fn a_changed_key_prompt_disappears_when_the_session_ends() {
    let (mut a, pane) = app();
    ask(&mut a, pane, prompt(Some(4)));
    a.exited(pane, Some(1));
    assert!(a.ssh_host_keys.is_empty());
}

#[test]
fn an_unanswered_prompt_disappears_when_authentication_finishes() {
    let (mut a, pane) = app();
    ask(&mut a, pane, prompt(None));
    a.ssh_event(pane, SshEvent::Finished);
    assert!(a.ssh_host_keys.is_empty());
}

#[test]
fn clicking_a_button_answers() {
    let (mut a, pane) = app();
    ask(&mut a, pane, prompt(None));
    let rect = a.layout.panes.iter().find(|(id, _)| *id == pane).map(|(_, r)| *r).unwrap_or(a.chrome.content);
    let bounds = a.pane_terminal_rect(pane, rect);
    let geo = a.ssh_host_keys[&pane].geometry(bounds, a.ui());
    let trust = geo.buttons[2];
    assert_eq!(a.ssh_host_key_click(pane, bounds, trust.x + 2.0, trust.y + 2.0, MouseButton::Left), Some(true));
    assert_eq!(answers(&mut a), [HostKeyDecision::Trust]);
}

#[test]
fn a_host_key_question_ignores_a_key_already_on_its_way() {
    let (mut a, pane) = app();
    a.ssh_event(pane, SshEvent::HostKey(prompt(None)));
    key(&mut a, Key::Enter, Mods::NONE);
    assert!(answers(&mut a).is_empty());
    crate::support::settle(&mut a);
    key(&mut a, Key::Enter, Mods::NONE);
    assert_eq!(answers(&mut a), [HostKeyDecision::Once]);
}

#[test]
fn a_key_of_another_type_names_the_stored_one_and_defaults_to_cancel() {
    let (mut a, pane) = app();
    let stored = aster_proto::ssh::StoredHostKey { algorithm: "ecdsa-sha2-nistp256".into(), line: 9 };
    a.ssh_event(pane, SshEvent::HostKey(HostKeyPrompt { other_key: Some(stored), ..prompt(None) }));
    let panel = &a.ssh_host_keys[&pane];
    assert_eq!(panel.buttons(), [Button::Copy, Button::Once, Button::Trust, Button::Cancel]);
    assert!(panel.text_before().contains("ecdsa-sha2-nistp256") && panel.text_before().contains("ssh-ed25519"));
    assert!(panel.text_after().contains("line 9"));
    crate::support::settle(&mut a);
    key(&mut a, Key::Enter, Mods::NONE);
    assert_eq!(answers(&mut a), [HostKeyDecision::Cancel]);
}
