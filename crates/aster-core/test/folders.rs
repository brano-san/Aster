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

#[test]
fn queued_snapshot_and_layout_saves_keep_hidden_ids_unique() {
    use crate::session::ProfileLayout;
    let (mut a, id, rx) = app();
    a.panes.get_mut(&id).unwrap().source_profile.id = "temporary".into();
    a.run(Action::SplitRight);
    for name in ["first", "second"] {
        a.panes.get_mut(&id).unwrap().source_profile.name = name.into();
        a.save_snapshot("both");
        a.save_as_profile(true);
    }
    assert!(a.config.snapshots.is_empty());
    assert!(a.config.profiles.is_empty());
    answer(rx.try_recv().unwrap(), "resolved");
    a.woken();
    let config = Config::parse(&a.config.to_text()).unwrap();
    let ids: std::collections::HashSet<_> = config.profiles.iter().map(|p| &p.id).collect();
    assert_eq!(ids.len(), config.profiles.len());
    let saved_name = |layout: &ProfileLayout| {
        let ProfileLayout::Split { a, .. } = layout else { panic!() };
        let ProfileLayout::Pane { profile, .. } = &**a else { panic!() };
        config.profiles.iter().find(|p| p.hidden && p.id == *profile).unwrap().name.clone()
    };
    assert_eq!(saved_name(&config.snapshots[0].tabs[0].layout), "second");
    let layouts: Vec<_> = config.profiles.iter().filter_map(|p| p.layout.as_ref()).map(saved_name).collect();
    assert_eq!(layouts, ["first", "second"]);
}

#[test]
fn output_probes_coalesce_but_commands_copy_and_pid_changes_are_immediate() {
    let (mut a, id, rx) = app();
    use std::time::{Duration, Instant};
    let start = Instant::now();
    a.config.appearance.pane_titles = true;
    let mut count = 0;
    for tick in 0..3000 {
        a.panes[&id].terminal.lock().feed(b"x");
        a.observe_folder_at(id, start + Duration::from_millis(10 * tick));
        for work in rx.try_iter() {
            count += 1;
            work.run(|_| Some("home".into()));
        }
        a.poll_folders();
    }
    assert_eq!(count, 60);
    let next = start + Duration::from_secs(30);
    assert_eq!(a.panes[&id].folder.due, Some(next));
    a.poll_folder_timers(next);
    rx.try_recv().unwrap().run(|_| Some("last".into()));
    a.poll_folders();
    assert_eq!(a.pane_cwd(id).as_deref(), Some("last"));
    a.poll_folder_timers(next);
    assert!(rx.try_recv().is_err());
    a.panes.get_mut(&id).unwrap().command_seq += 1;
    a.observe_folder_at(id, next);
    rx.try_recv().unwrap().run(|_| None);
    a.run(Action::CopyCurrentPath);
    rx.try_recv().unwrap().run(|_| Some("copied".into()));
    a.poll_folders();
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::SetClipboard(s) if s == "copied")));
    a.panes[&id].terminal.lock().feed(b"x");
    a.observe_folder_at(id, next);
    a.set_pane_pid(id, 43);
    assert_eq!(a.panes[&id].folder.due, None);
    a.observe_folder_at(id, next);
    rx.try_recv().unwrap().run(|pid| { assert_eq!(pid, 43); None });
}

#[test]
fn folder_rechecks_after_inflight_probe() {
    use std::time::{Duration, Instant};
    for changed in ["output", "reported", "pid", "generation"] {
        let (mut a, id, rx) = app();
        let start = Instant::now();
        a.config.appearance.pane_titles = true;
        a.observe_folder_at(id, start);
        rx.try_recv().unwrap().run(|_| {
            for tick in [100, 200, 400] {
                a.panes[&id].terminal.lock().feed(b"x");
                a.observe_folder_at(id, start + Duration::from_millis(tick));
            }
            a.poll_folder_timers(start + Duration::from_millis(500));
            assert!(rx.try_recv().is_err());
            match changed {
                "reported" => a.panes[&id].terminal.lock().feed(b"\x1b]7;file:///current\x07"),
                "pid" => a.set_pane_pid(id, 43),
                "generation" => a.panes.get_mut(&id).unwrap().generation += 1,
                _ => {}
            }
            Some("old".into())
        });
        a.poll_folders();
        if changed == "output" {
            rx.try_recv().unwrap().run(|_| Some("new".into()));
            a.poll_folders();
            assert_eq!(a.pane_cwd(id).as_deref(), Some("new"));
        }
        assert!(rx.try_recv().is_err());
    }
}

#[test]
fn inactive_closed_tab_resolves_ready_folder_before_serialization() {
    let (mut a, _, rx) = app();
    a.config.terminal.remember_closed_tabs = true;
    a.closed_tabs.push(a.tab_state(0).unwrap());
    let mut inactive = a.replace_workspace(crate::workspaces::Workspace { name: Some("new".into()), ..Default::default() });
    inactive.tabs.clear();
    a.workspaces.push(inactive);
    let mut state = crate::session::SessionState { windows: vec![a.snapshot()], ..Default::default() };
    answer(rx.try_recv().unwrap(), "resolved");
    state.resolve_folders();
    let restored = crate::session::SessionState::parse(&state.to_text()).unwrap();
    let crate::session::NodeState::Pane(p) = &restored.windows[0].workspaces[0].closed[0].root else { panic!() };
    assert_eq!(p.cwd.as_deref(), Some("resolved"));
}

#[test]
fn a_missing_start_folder_is_told_only_when_the_user_named_it() {
    let (mut a, _, _) = app();
    let told = |a: &mut App, dir: &str| {
        a.tab_toast = None;
        a.start_folder_missing(a.focused_pane().unwrap(), dir);
        a.tab_toast.is_some()
    };
    a.open_tab_at(Profile { cwd: Some("work".into()), ..Profile::new("local:c", "C", "c", &[]) }, None);
    assert!(told(&mut a, "work"));
    assert!(!told(&mut a, "home"), "the fallback of the profile was not chosen by the user");
    a.open_tab_at(Profile::new("local:c", "C", "c", &[]), Some("inherited".into()));
    assert!(!told(&mut a, "inherited"));
    a.open_folder("asked".into());
    assert!(told(&mut a, "asked"));
}
