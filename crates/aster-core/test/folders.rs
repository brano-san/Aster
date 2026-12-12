use super::*;
use crate::{config::Config, keymap::Action};
use std::sync::mpsc::{channel, Receiver};

fn app() -> (App, PaneId, Receiver<Work>) {
    let (tx, rx) = channel();
    let mut a = App::new(Config::default(), vec![Profile::new("local:a", "A", "a", &[])], true, None, Arc::new(|| {}));
    a.set_folder_queue(Arc::new(move |work| tx.send(work).unwrap()));
    a.open_default_tab();
    let id = a.focused_pane().unwrap();
    a.panes.get_mut(&id).unwrap().pending = None;
    a.set_pane_pid(id, 42);
    a.take_effects();
    (a, id, rx)
}

fn answer(work: Work, dir: &'static str) {
    std::thread::spawn(move || work.run(|_| Some(dir.into()))).join().unwrap();
}

#[test]
fn queued_reads_coalesce_and_move_with_the_pane() {
    let (mut a, id, rx) = app();
    a.run(Action::CopyCurrentPath);
    a.folder_lookup(id);
    let work = rx.try_recv().unwrap();
    assert!(rx.try_recv().is_err());
    let mut b = App::new(Config::default(), Vec::new(), true, None, Arc::new(|| {}));
    assert!(a.move_live_pane(id, &mut b));
    answer(work, "moved");
    a.woken();
    b.woken();
    assert_eq!(b.pane_cwd(id).as_deref(), Some("moved"));
    assert!(b.take_effects().iter().any(|e| matches!(e, Effect::SetClipboard(s) if s == "moved")));
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::SetClipboard(_))));
}

#[test]
fn a_new_report_wins_over_the_process_and_a_closed_pane_drops_its_reply() {
    let (mut a, id, rx) = app();
    a.run(Action::CopyCurrentPath);
    a.panes[&id].terminal.lock().feed(b"\x1b]7;file:///current\x07");
    answer(rx.try_recv().unwrap(), "stale");
    a.woken();
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::SetClipboard(s) if s == "/current")));
    let (mut a, id, rx) = app();
    a.run(Action::CopyCurrentPath);
    a.close_pane(id);
    answer(rx.try_recv().unwrap(), "late");
    a.woken();
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::SetClipboard(_))));
}

#[test]
fn reverse_answers_and_reused_pids_cannot_restore_an_old_directory() {
    for restart in [false, true] {
        let (mut a, id, rx) = app();
        a.folder_lookup(id);
        let work = rx.try_recv().unwrap();
        let (entered, busy) = channel();
        let (resume, gate) = channel();
        let worker = std::thread::spawn(move || work.run(|_| {
            entered.send(()).unwrap();
            gate.recv_timeout(std::time::Duration::from_secs(3)).unwrap();
            Some("older".into())
        }));
        busy.recv_timeout(std::time::Duration::from_secs(3)).unwrap();
        if restart {
            a.panes.get_mut(&id).unwrap().generation += 1;
            a.set_pane_pid(id, 42);
        }
        a.run(Action::CopyCurrentPath);
        answer(rx.try_recv().unwrap(), "newer");
        a.woken();
        resume.send(()).unwrap();
        worker.join().unwrap();
        a.woken();
        assert_eq!(a.pane_cwd(id).as_deref(), Some("newer"));
        assert_eq!(a.take_effects().iter().filter_map(|e| if let Effect::SetClipboard(t) = e { Some(t.as_str()) } else { None }).collect::<Vec<_>>(), ["newer"]);
        a.set_pane_pid(id, 42);
        assert!(a.pane_cwd(id).is_none());
    }
}

#[test]
fn a_split_after_a_directory_change_waits_for_a_fresh_read() {
    for action in [Action::SplitRight, Action::NewTab, Action::ToggleFloating] {
        let (mut a, id, rx) = app();
        a.panes[&id].terminal.lock().set_cwd(Some("initial".into()));
        a.folder_lookup(id);
        answer(rx.try_recv().unwrap(), "cached");
        a.woken();
        assert_eq!(a.pane_cwd(id).as_deref(), Some("cached"));
        a.run(action);
        let child = a.focused_pane().unwrap();
        assert_ne!(id, child);
        assert!(!a.panes.get_mut(&child).unwrap().prepare_folder(&None));
        answer(rx.try_recv().unwrap(), "fresh");
        a.woken();
        assert_eq!(a.panes[&child].pending.as_ref().unwrap().cwd.as_deref(), Some("fresh"));
    }
}

#[test]
fn explicit_and_remote_destinations_do_not_probe_the_local_shell() {
    let (mut a, id, rx) = app();
    let mut profile = Profile::new("local:b", "B", "b", &[]);
    profile.cwd = Some("explicit".into());
    a.open_tab(profile);
    assert_eq!(a.panes[&a.focused_pane().unwrap()].pending.as_ref().unwrap().cwd.as_deref(), Some("explicit"));
    a.cli_focus(id);
    a.open_tab(Profile { ssh: Some("host".into()), ..Default::default() });
    assert!(rx.try_recv().is_err());
}

#[test]
fn folder_rules_git_and_layout_saves_share_the_resolved_directory() {
    let (mut a, id, rx) = app();
    let mut config = a.config.clone();
    config.appearance.pane_titles = true;
    config.tab_rules = vec![crate::tab_rules::Rule { folder: Some("project".into()), color: Some("#448899".into()), ..Default::default() }];
    a.set_config(config);
    a.run(Action::SplitRight);
    a.run(Action::SaveLayout);
    a.save_snapshot("both");
    a.woken();
    assert!(a.config.snapshots.is_empty());
    let work = rx.try_recv().unwrap();
    assert!(rx.try_recv().is_err());
    answer(work, "project");
    a.woken();
    assert_eq!(a.panes[&id].tab_rule.index, Some(0));
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::GitStatus { pane, dir, .. } if *pane == id && dir == "project")));
    assert_eq!(a.config.snapshots.len(), 1);
    let text = a.config.to_text();
    assert!(text.matches("cwd = \"project\"").count() >= 4, "{text}");
}

#[test]
fn a_full_session_resolves_after_close_and_skips_private_processes() {
    let (mut a, id, rx) = app();
    a.open_tab_at(Profile { private: true, name: "private-profile".into(), ..Profile::default() }, None);
    let private = a.focused_pane().unwrap();
    a.set_pane_pid(private, 77);
    a.session_checkpoint();
    assert!(rx.try_recv().is_err());
    a.close_now(crate::close::CloseTarget::Window);
    let mut state = crate::session::SessionState { windows: vec![a.session_snapshot()], ..Default::default() };
    assert!(a.terminal(id).is_none());
    let work = rx.try_recv().unwrap();
    assert_eq!(work.0.0.pid, 42);
    assert!(rx.try_recv().is_err());
    answer(work, "saved");
    state.resolve_folders();
    let text = state.to_text();
    assert!(text.contains("saved") && !text.contains("private-profile"));
    let restored = crate::session::SessionState::parse(&text).unwrap();
    assert_eq!(restored.to_text(), text);
    assert_eq!(restored.windows[0].tabs.len(), 1);
    let crate::session::NodeState::Pane(p) = &restored.windows[0].tabs[0].root else { panic!() };
    assert_eq!(p.cwd.as_deref(), Some("saved"));
}

#[test]
fn a_report_during_a_multi_pane_save_overrides_an_earlier_reply() {
    let (mut a, id, rx) = app();
    a.open_tab_at(Profile::new("local:b", "B", "b", &[]), None);
    let other = a.focused_pane().unwrap();
    a.set_pane_pid(other, 77);
    a.save_snapshot("both");
    let first = rx.try_recv().unwrap();
    assert_eq!(first.0.0.pane, id);
    answer(first, "superseded");
    a.woken();
    assert!(a.config.snapshots.is_empty());
    a.panes[&id].terminal.lock().feed(b"\x1b]7;file:///current\x07");
    answer(rx.try_recv().unwrap(), "second");
    a.woken();
    let text = a.config.to_text();
    assert!(text.contains("/current") && text.contains("second") && !text.contains("superseded"));
}

#[test]
fn deferred_copy_checks_the_source_lifetime_and_latest_report() {
    for close in [false, true] {
        let (mut a, id, rx) = app();
        let (tx, clipboard) = channel();
        a.set_clipboard_queue(Some(Arc::new(move |read| tx.send(read).unwrap())));
        a.run(Action::CopyCurrentPath);
        let read = clipboard.try_recv().unwrap();
        answer(rx.try_recv().unwrap(), "old");
        if close { a.close_pane(id); } else { a.panes[&id].terminal.lock().feed(b"\x1b]7;file:///new\x07"); }
        assert_eq!(std::thread::spawn(read).join().unwrap().as_deref(), (!close).then_some("/new"));
    }
}
