use super::*;
use crate::config::Config;
use crate::profile::{OnExit, Profile};
use std::sync::Arc;

#[test]
fn the_tracker_follows_connect_drop_and_reconnect() {
    let start = Instant::now();
    let mut tracker = Tracker::default();
    tracker.connecting(false);
    assert_eq!(tracker.status, Some(Status::Connecting { attempt: 0 }));
    tracker.connected(start);
    assert_eq!(tracker.status.as_ref().map(Status::tone), Some(Tone::Good));
    let at = start + Duration::from_secs(5);
    tracker.ended("lost".into(), start, Some(at));
    assert_eq!(tracker.status, Some(Status::Reconnecting { attempt: 1, at, reason: "lost".into(), ended: start }));
    tracker.connecting(true);
    assert_eq!(tracker.status, Some(Status::Connecting { attempt: 1 }));
    tracker.ended("again".into(), start, Some(at));
    assert!(matches!(tracker.status, Some(Status::Reconnecting { attempt: 2, .. })));
    tracker.cancelled();
    assert_eq!(tracker.status, Some(Status::Disconnected { reason: "again".into(), ended: start }));
    tracker.connected(start);
    tracker.ended("x".into(), start, Some(at));
    assert!(matches!(tracker.status, Some(Status::Reconnecting { attempt: 1, .. })));
}

#[test]
fn labels_and_details_describe_each_state() {
    let now = Instant::now();
    assert_eq!(Status::Connecting { attempt: 0 }.label(now), "Connecting…");
    assert_eq!(Status::Connecting { attempt: 2 }.label(now), "Reconnecting… (attempt 2)");
    assert_eq!(Status::Connected { since: now }.label(now), "Connected");
    let waiting = Status::Reconnecting { attempt: 2, at: now + Duration::from_millis(4200), reason: "lost".into(), ended: now };
    assert_eq!(waiting.label(now), "Reconnecting in 5 seconds (attempt 2)");
    assert_eq!(waiting.details(now).as_deref(), Some("lost · just now"));
    let down = Status::Disconnected { reason: "refused".into(), ended: now };
    assert_eq!(down.label(now + Duration::from_secs(120)), "Disconnected");
    assert_eq!(down.details(now + Duration::from_secs(120)).as_deref(), Some("refused · 2 minutes ago"));
    assert!(down.can_reconnect() && waiting.can_reconnect());
    assert!(!Status::Connected { since: now }.can_reconnect());
    assert_eq!(Status::Connecting { attempt: 0 }.details(now), None);
}

fn ssh_app(on_exit: OnExit) -> (App, PaneId) {
    let mut ssh = Profile::new("ssh:box", "Box", "ssh", &[]);
    ssh.ssh = Some("me@box".into());
    ssh.on_exit = on_exit;
    let mut a = App::new(Config::default(), vec![ssh.clone()], true, None, Arc::new(|| {}));
    a.set_viewport(1000, 700, 1.0);
    a.open_tab(ssh);
    a.chrome = a.tab_chrome();
    let pane = a.focused_pane().unwrap();
    let launch = a.panes.get_mut(&pane).unwrap().pending.take();
    a.panes.get_mut(&pane).unwrap().retry_launch = launch.map(Box::new);
    a.panes.get_mut(&pane).unwrap().ssh_connecting = true;
    a.ssh_status.entry(pane).or_default().connecting(false);
    a.take_effects();
    (a, pane)
}

#[test]
fn pane_events_drive_the_status() {
    let (mut a, pane) = ssh_app(OnExit::Keep);
    assert_eq!(a.pane_ssh_status(pane), Some(&Status::Connecting { attempt: 0 }));
    a.set_pane_pid(pane, 42);
    assert!(matches!(a.pane_ssh_status(pane), Some(Status::Connected { .. })));
    a.exited(pane, Some(255));
    assert!(matches!(a.pane_ssh_status(pane), Some(Status::Disconnected { reason, .. }) if reason == "The session ended with code 255"));
    a.release_pane(pane);
    assert_eq!(a.pane_ssh_status(pane), None);
}

#[test]
fn a_reconnecting_profile_shows_the_countdown_and_a_failed_spawn_shows_its_message() {
    let (mut a, pane) = ssh_app(OnExit::Reconnect);
    a.set_pane_pid(pane, 42);
    a.exited(pane, None);
    assert!(matches!(a.pane_ssh_status(pane), Some(Status::Reconnecting { attempt: 1, .. })));
    let (mut a, pane) = ssh_app(OnExit::Keep);
    a.spawn_failed(pane, "cannot connect to box:22: refused");
    assert!(matches!(a.pane_ssh_status(pane), Some(Status::Disconnected { reason, .. }) if reason == "cannot connect to box:22: refused"));
}

#[test]
fn a_failed_ssh_session_reconnects_on_any_key_instead_of_closing() {
    let (mut a, pane) = ssh_app(OnExit::Auto);
    a.set_pane_pid(pane, 42);
    a.exited(pane, Some(255));
    assert!(a.panes[&pane].terminal.lock().buffer_text().contains("Press any key to reconnect"));
    a.on_event(crate::input::Event::Char('x'));
    assert!(a.panes.contains_key(&pane));
    assert!(a.panes[&pane].exited.is_none());
    assert!(a.take_effects().iter().any(|e| matches!(e, crate::app::Effect::Spawn { pane: p, reconnecting: true, .. } if *p == pane)));
    assert_eq!(a.pane_ssh_status(pane), Some(&Status::Connecting { attempt: 1 }));
    a.spawn_failed(pane, "SSH handshake with box:22 timed out after 20000 ms");
    a.write(pane, b"\r".to_vec());
    assert!(a.panes.contains_key(&pane));
    assert!(a.take_effects().iter().any(|e| matches!(e, crate::app::Effect::Spawn { .. })));
}

#[test]
fn a_cleanly_ended_or_cancelled_ssh_session_still_closes_on_a_key() {
    let (mut a, pane) = ssh_app(OnExit::Keep);
    a.set_pane_pid(pane, 42);
    a.exited(pane, Some(0));
    a.write(pane, b"x".to_vec());
    assert!(!a.panes.contains_key(&pane));
    let (mut a, pane) = ssh_app(OnExit::Reconnect);
    a.set_pane_pid(pane, 42);
    a.exited(pane, Some(255));
    a.on_event(crate::input::Event::Char('x'));
    assert!(a.panes.contains_key(&pane));
    a.on_event(crate::input::Event::Char('x'));
    assert!(!a.panes.contains_key(&pane));
}

#[test]
fn local_panes_have_no_ssh_status() {
    let mut a = App::new(Config::default(), vec![Profile::new("local:a", "A", "a.exe", &[])], true, None, Arc::new(|| {}));
    a.set_viewport(1000, 700, 1.0);
    a.open_default_tab();
    let pane = a.focused_pane().unwrap();
    a.set_pane_pid(pane, 1);
    a.exited(pane, Some(1));
    assert_eq!(a.pane_ssh_status(pane), None);
}

#[test]
fn persistent_retry_caps_and_resets_only_after_a_minute_online() {
    let start = Instant::now();
    let mut retry = Retry::default();
    for seconds in [1, 2, 4, 8, 16, 30, 30] {
        assert_eq!(retry.delay(start), Duration::from_secs(seconds));
    }
    retry.connected(start);
    assert_eq!(retry.delay(start + Duration::from_secs(59)), Duration::from_secs(30));
    retry.connected(start);
    retry.connected(start + Duration::from_secs(59));
    assert_eq!(retry.delay(start + Duration::from_secs(60)), Duration::from_secs(1));
}

#[test]
fn persistent_auth_failure_waits_for_manual_enter() {
    let (mut app, pane) = ssh_app(OnExit::Reconnect);
    app.panes.get_mut(&pane).unwrap().profile.ssh_options.get_or_insert_with(Default::default).remote_session = Some(true);
    app.exited(pane, Some(255));
    assert!(app.panes[&pane].disconnected);
    assert!(matches!(app.pane_ssh_status(pane), Some(Status::Disconnected { .. })));
    assert!(app.task_key(crate::input::Key::Enter));
    assert!(app.take_effects().iter().any(|e| matches!(e, crate::app::Effect::Spawn { .. })));
}

#[test]
fn native_session_success_and_manual_retries_follow_session_events() {
    use aster_proto::ssh::SshEvent;
    let (mut a, pane) = ssh_app(OnExit::Keep);
    a.ssh_event(pane, SshEvent::Forwards(Vec::new()));
    assert!(a.pane_connecting(pane));
    a.ssh_event(pane, SshEvent::ConnectedHost("node.example".into()));
    assert!(!a.pane_connecting(pane));
    assert!(matches!(a.pane_ssh_status(pane), Some(Status::Connected { .. })));
    assert_eq!(a.panes[&pane].tab_rule.ssh_host.as_deref(), Some("node.example"));
    assert_eq!(a.ssh_label(pane, a.pane_ssh_status(pane).unwrap(), a.clock()), "Connected · node.example");
    a.exited(pane, Some(255));
    for n in 1..=3 {
        assert!(matches!(a.pane_ssh_status(pane), Some(Status::Disconnected { .. })));
        a.restart_session(pane);
        assert_eq!(a.pane_ssh_status(pane), Some(&Status::Connecting { attempt: n }));
        if n < 3 { a.spawn_failed(pane, "refused"); }
    }
    a.ssh_event(pane, SshEvent::ConnectedHost("node.example".into()));
    let status = a.pane_ssh_status(pane).cloned();
    assert!(matches!(status, Some(Status::Connected { .. })));
    a.ssh_event(pane, SshEvent::Forwards(Vec::new()));
    assert_eq!(a.pane_ssh_status(pane), status.as_ref());
    a.restart_session(pane);
    assert_eq!(a.pane_ssh_status(pane), Some(&Status::Connecting { attempt: 1 }));
}

#[test]
fn native_retry_keeps_attempts_through_failures_and_manual_disconnect() {
    let (mut a, pane) = ssh_app(OnExit::Keep);
    a.spawn_failed(pane, "refused");
    a.restart_session(pane);
    a.spawn_failed(pane, "refused again");
    a.restart_session(pane);
    assert_eq!(a.pane_ssh_status(pane), Some(&Status::Connecting { attempt: 2 }));
    a.run(crate::keymap::Action::DisconnectTab);
    assert!(matches!(a.pane_ssh_status(pane), Some(Status::Disconnected { .. })));
}

#[test]
fn a_narrow_toolbar_shrinks_reconnect_before_the_status_text() {
    let mut a = crate::support::ready(Default::default());
    crate::i18n::set_language("ru");
    a.set_viewport(404, 312, 1.0);
    a.open_tab(crate::profile::Profile { name: "Closed port".into(), ssh: Some("tester@host".into()), ..Default::default() });
    let id = a.focused_pane().unwrap();
    let rect = aster_gfx::render::Rect::new(0.0, 36.0, 404.0, 276.0);
    a.ssh_status.clear();
    let idle = a.ssh_toolbar(id, rect).unwrap();
    assert!(idle.buttons[0].w > 100.0);
    let now = a.clock();
    a.ssh_status.entry(id).or_default().ended("connection refused".into(), now, None);
    let toolbar = a.ssh_toolbar(id, rect).unwrap();
    assert!(toolbar.status.unwrap().w >= 120.0);
    assert!(toolbar.buttons[0].w >= 28.0);
    assert!(toolbar.status.unwrap().right() < toolbar.buttons[0].x);
    let wide = a.ssh_toolbar(id, aster_gfx::render::Rect::new(0.0, 36.0, 1184.0, 756.0)).unwrap();
    assert!(wide.buttons[0].w > 100.0);
    crate::i18n::set_language("en");
}

#[test]
fn typing_in_the_search_field_keeps_the_pending_reconnect() {
    use crate::input::{Event, Key, Mods};
    let (mut a, pane) = ssh_app(OnExit::Reconnect);
    a.set_pane_pid(pane, 42);
    a.exited(pane, None);
    let at = a.panes[&pane].reconnect_at.unwrap();
    a.run(crate::keymap::Action::Search);
    a.on_event(Event::Key { key: Key::Char('X'), mods: Mods::NONE, pressed: true });
    a.on_event(Event::Char('x'));
    assert_eq!(a.search.as_ref().unwrap().query, "x");
    assert_eq!(a.panes[&pane].reconnect_at, Some(at));
}

#[test]
fn the_port_forward_menu_closes_with_its_session() {
    use crate::overlay::OverlayKind;
    let (mut a, pane) = ssh_app(OnExit::Keep);
    a.set_pane_pid(pane, 42);
    a.set_ssh_forwards(pane, vec![]);
    a.open_overlay(OverlayKind::SshPorts(pane));
    assert!(a.overlay.is_some());
    a.exited(pane, Some(255));
    assert!(a.overlay.is_none());
}
