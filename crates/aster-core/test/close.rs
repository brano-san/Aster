use super::*;
use crate::config::Config;
use crate::input::{Event, Key, Mods};
use crate::keymap::Action;
use crate::profile::Profile;
use std::sync::Arc;

fn app(tabs: usize) -> App {
    let mut a = crate::support::with_tabs(Profile::new("local:a", "Shell", "a.exe", &[]), tabs);
    set_children_probe(&mut a, |pid| if pid == 7 { vec!["ping.exe".to_owned(), "vim.exe".to_owned()] } else { Vec::new() });
    a.take_effects();
    a
}

fn set_children_probe(a: &mut App, probe: impl Fn(u32) -> Vec<String> + Send + Sync + 'static) {
    a.set_children_batch_probe(Arc::new(move |pids| Ok(pids.iter().flat_map(|&pid| probe(pid)).collect())));
}

fn busy(a: &mut App, tab: usize) {
    let pane = a.tabs[tab].focus;
    a.set_pane_pid(pane, 7);
}

fn key(a: &mut App, k: Key) {
    a.on_event(Event::Key { key: k, mods: Mods::NONE, pressed: true });
}

#[test]
fn idle_tabs_close_at_once_and_busy_ones_ask_first() {
    let mut a = app(2);
    a.run(Action::CloseTab);
    assert_eq!(a.tabs.len(), 1);
    assert!(a.close_confirm().is_none());
    busy(&mut a, 0);
    a.run(Action::CloseTab);
    a.wait_close_probe();
    assert_eq!(a.tabs.len(), 1);
    assert_eq!(a.close_confirm().map(|c| c.programs.clone()), Some(vec!["ping.exe".to_owned(), "vim.exe".to_owned()]));
    key(&mut a, Key::Escape);
    assert!(a.close_confirm().is_none());
    assert_eq!(a.tabs.len(), 1);
    a.run(Action::CloseTab);
    a.wait_close_probe();
    crate::support::settle(&mut a);
    key(&mut a, Key::Enter);
    assert!(a.tabs.is_empty());
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::Close)));
}

#[test]
fn closing_other_tabs_asks_once_for_all_of_them() {
    let mut a = app(4);
    busy(&mut a, 0);
    busy(&mut a, 2);
    a.activate(3);
    a.run(Action::CloseOtherTabs);
    a.wait_close_probe();
    assert_eq!(a.tabs.len(), 4);
    assert_eq!(a.close_confirm().map(|c| c.target.clone()).map(|t| matches!(t, CloseTarget::Tabs(r) if r.len() == 3)), Some(true));
    let geo = a.close_geometry().unwrap();
    let (x, y) = (geo.buttons[0].x + 4.0, geo.buttons[0].y + 4.0);
    a.on_event(Event::MouseDown { x, y, button: crate::input::MouseButton::Left, clicks: 1 });
    assert_eq!(a.tabs.len(), 1);
}

#[test]
fn the_window_close_button_asks_and_the_setting_turns_it_off() {
    let mut a = app(1);
    busy(&mut a, 0);
    a.on_event(Event::CloseRequested);
    assert!(a.close_confirm().is_some());
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::Close)));
    key(&mut a, Key::Escape);
    let mut config = Config::default();
    config.terminal.confirm_close = false;
    a.set_config(config);
    a.on_event(Event::CloseRequested);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Close)));
}

#[test]
fn active_ssh_connections_have_their_own_close_confirmation() {
    let mut a = app(1);
    let mut config = Config::default();
    config.terminal.confirm_close = false;
    a.set_config(config.clone());
    a.open_tab(Profile { name: "Remote profile".into(), ssh: Some("ann@host".into()), ..Profile::default() });
    a.take_effects();
    a.run(Action::CloseTab);
    assert_eq!(a.tabs.len(), 2);
    assert!(a.close_confirm().is_some_and(|confirm| confirm.ssh));
    key(&mut a, Key::Escape);
    config.ssh.warn_on_close = false;
    a.set_config(config);
    a.run(Action::CloseTab);
    assert_eq!(a.tabs.len(), 1);
}

#[test]
fn ending_the_session_never_asks() {
    let mut a = app(1);
    busy(&mut a, 0);
    a.on_event(Event::SessionEnding);
    assert!(a.close_confirm().is_none());
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Close)));
}

#[test]
fn a_confirmed_window_close_keeps_the_tabs_for_the_session_file() {
    let mut a = app(2);
    busy(&mut a, 1);
    a.on_event(Event::CloseRequested);
    a.wait_close_probe();
    assert_eq!(a.session_snapshot().tabs.len(), 2);
    crate::support::settle(&mut a);
    key(&mut a, Key::Enter);
    assert!(a.tabs.is_empty());
    assert_eq!(a.session_snapshot().tabs.len(), 2);
    let mut b = app(1);
    b.run(Action::CloseTab);
    assert!(b.session_snapshot().tabs.is_empty(), "closing the last tab leaves an empty session");
}

#[test]
fn masked_last_command_output_never_copies_token_values() {
    let mut a = app(1);
    a.apply_setting("privacy.mask-secrets", "copies-and-exports".into());
    let pane = a.focused_pane().unwrap();
    a.terminal(pane).unwrap().lock().feed(b"\x1b]133;A\x07$ \x1b]133;B\x07env\r\n\x1b]133;C\x07AUTH_TOKEN=example\r\n\x1b]133;D;0\x07");
    a.run(Action::CopyCommandOutput);
    let text = a.take_effects().into_iter().find_map(|e| if let Effect::SetClipboard(s) = e { Some(s) } else { None }).unwrap();
    assert_eq!(text.trim(), "AUTH_TOKEN=[redacted]");
}

#[test]
fn hidden_floating_connection_participates_in_window_confirmation() {
    let mut a = app(1);
    a.toggle_floating();
    let id = a.visible_floating().unwrap();
    a.panes.get_mut(&id).unwrap().profile.ssh = Some("host".into());
    a.hide_floating();
    a.on_event(Event::CloseRequested);
    assert!(a.close_confirm().is_some_and(|c| c.ssh));
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::Close)));
}

#[test]
fn closing_thirty_panes_never_probes_children_on_the_ui_thread() {
    let mut a = app(30);
    let thread = std::thread::current().id();
    let ui_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let calls = ui_calls.clone();
    set_children_probe(&mut a, move |_| {
        if std::thread::current().id() == thread { calls.fetch_add(1, Ordering::Relaxed); }
        vec![String::from("job")]
    });
    for index in 0..30 { a.set_pane_pid(a.tabs[index].focus, index as u32 + 1); }
    a.on_event(Event::CloseRequested);
    a.wait_close_probe();
    assert_eq!(a.close_confirm().unwrap().programs, ["job"]);
    assert_eq!(ui_calls.load(Ordering::Relaxed), 0);
}

#[test]
fn pending_close_discards_changed_panes_and_can_be_cancelled() {
    for cancel in [false, true] {
        let mut a = app(1);
        let pane = a.tabs[0].focus;
        a.set_pane_pid(pane, 42);
        a.run(Action::CloseTab);
        if cancel { key(&mut a, Key::Escape); } else {
            a.panes.get_mut(&pane).unwrap().generation += 1;
            a.wait_close_probe();
        }
        a.woken();
        assert_eq!(a.tabs.len(), 1);
        assert!(a.close_confirm().is_none());
    }
}
#[test]
fn one_batch_per_close_deduplicates_pids_and_errors_require_confirmation() {
    let mut a = app(30);
    let (tx, rx) = std::sync::mpsc::channel();
    a.set_children_batch_probe(Arc::new(move |pids| {
        tx.send(pids.to_owned()).unwrap();
        Err(std::io::Error::other("probe"))
    }));
    for index in 0..30 { a.set_pane_pid(a.tabs[index].focus, (index % 15) as u32 + 1); }
    a.on_event(Event::CloseRequested);
    a.wait_close_probe();
    assert_eq!(rx.recv().unwrap(), (1..=15).collect::<Vec<_>>());
    assert!(rx.try_recv().is_err());
    assert_eq!(a.tabs.len(), 30);
    assert!(!a.close_confirm().unwrap().programs.is_empty());
    key(&mut a, Key::Escape);
    assert!(a.close_confirm().is_none());
}

#[test]
fn watch_rearms_after_move_or_undo() {
    for moving in [true, false] {
        let mut a = app(2);
        let mut b = app(0);
        a.config.terminal.undo_close_seconds = 30;
        busy(&mut a, 0);
        let pane = a.tabs[0].focus;
        let old = command_probe_id();
        a.tabs[0].command_watch = CommandWatch::Polling { pane, after: 12, busy: true, request: old };
        let owner = if moving {
            assert!(a.move_live_pane(pane, &mut b));
            a.command_probe_finished(old, Some(false));
            &mut b
        } else {
            a.close_user_tab(0);
            a.command_probe_finished(old, Some(false));
            assert!(a.undo_close());
            &mut a
        };
        owner.poll_commands(owner.clock());
        let next = owner.take_effects().into_iter().find_map(|e| match e { Effect::ProbeCommand { request, .. } => Some(request), _ => None }).unwrap();
        assert_ne!(old, next);
        owner.command_probe_finished(old, Some(false));
        assert!(owner.tabs.iter().any(|t| matches!(t.command_watch, CommandWatch::Polling { request, busy: true, after: 12, .. } if request == next)));
        owner.command_probe_finished(next, Some(false));
        assert!(owner.tabs.iter().any(|t| t.command_watch == CommandWatch::Finished));
    }
}

#[test]
fn a_long_question_wraps_and_a_low_window_keeps_the_buttons_inside() {
    crate::i18n::set_language("ru");
    let mut a = app(1);
    a.set_viewport(404, 312, 1.0);
    a.chrome = a.tab_chrome();
    a.confirm_programs(CloseTarget::Tabs(vec![a.focused_pane().unwrap()]), (0..9).map(|i| format!("p{i}")).collect());
    let single = a.close_geometry().unwrap();
    let mut g = aster_gfx::text::Gfx::new(crate::support::Mono, 512);
    a.frame(&mut g, false);
    let heading = a.close_confirm().unwrap().heading.clone();
    assert!(heading.len() > 1);
    assert_eq!(heading.concat(), crate::i18n::t("Close the tab? These programs are still running:"));
    let geo = a.close_geometry().unwrap();
    assert!(heading.iter().all(|line| line.chars().count() as f32 * 8.0 <= geo.title.w));
    assert!(geo.title.h > single.title.h);
    assert!(geo.listed < 6 && geo.listed > 0);
    assert!(geo.list.y >= geo.title.bottom());
    assert!(geo.frame.bottom() <= a.chrome.content.bottom());
    assert!(geo.buttons.iter().all(|b| b.y >= geo.list.bottom() && b.bottom() <= a.chrome.content.bottom()));
    crate::i18n::set_language("en");
}

#[test]
fn a_key_meant_for_the_checking_dialog_does_not_confirm_the_question_that_replaces_it() {
    for k in [Key::Enter, Key::Space] {
        let mut a = app(1);
        busy(&mut a, 0);
        a.run(Action::CloseTab);
        a.wait_close_probe();
        key(&mut a, k);
        assert_eq!(a.tabs.len(), 1);
        assert!(a.close_confirm().is_some());
        key(&mut a, Key::Escape);
        assert!(a.close_confirm().is_none());
    }
}
