use super::*;
use crate::app::Effect;
use crate::config::Config;
use crate::input::{Event, Key, Mods};
use aster_gfx::text::Gfx;
use std::sync::Arc;

use crate::support::Mono;

fn app() -> (App, Gfx<Mono>) {
    crate::i18n::set_language("en");
    let profiles = vec![Profile::new("local:a", "Shell A", "a.exe", &[]), Profile::new("local:b", "Shell B", "b.exe", &["-x"])];
    let mut a = App::new(Config::default(), profiles, true, Some("H".into()), Arc::new(|| {}));
    a.set_viewport(1000, 700, 1.0);
    (a, Gfx::new(Mono, 1024))
}

fn spawns(e: &[Effect]) -> Vec<(String, Vec<String>, Option<String>)> {
    e.iter().filter_map(|e| if let Effect::Spawn { launch, .. } = e { Some((launch.command.clone(), launch.args.clone(), launch.cwd.clone())) } else { None }).collect()
}

#[test]
fn combined_tabs_keep_widths_after_restore() {
    use crate::keymap::Action;
    use crate::panes::COPIES;
    for count in [20, 21, 32] {
        let (mut a, _) = app();
        for _ in 0..count { a.open_default_tab(); }
        a.tabs[0].title = Some("First".into());
        a.activate(count / 2);
        a.run(Action::SplitBottom);
        let order: Vec<_> = a.tabs.iter().flat_map(|tab| tab.root.panes()).collect();
        let focus = a.focused_pane().unwrap();
        a.run(Action::CombineTabs);
        assert_eq!(a.tabs[0].root.panes(), order);
        assert_eq!(a.tabs[0].focus, focus);
        let area = aster_gfx::render::Rect::new(0.0, 0.0, 3200.0, 600.0);
        let geometry = |app: &App| app.tabs[0].root.layout(area, 0.0).panes.into_iter().map(|(_, rect)| rect).collect::<Vec<_>>();
        COPIES.set(0);
        let before = geometry(&a);
        if count > 20 { assert!(COPIES.get() <= 5 * count); }
        assert!(before.iter().all(|rect| (rect.w - area.w / count as f32).abs() <= 1.0));
        assert_eq!(before[count / 2].h, 300.0);
        let state = SessionState { windows: vec![a.snapshot()], ..SessionState::default() };
        let saved = SessionState::parse(&state.to_text()).unwrap();
        let (mut restored, _) = app();
        assert!(restored.restore(&saved.windows[0]));
        assert_eq!(restored.tabs[0].title.as_deref(), Some("First"));
        assert_eq!(restored.tabs[0].focus, restored.tabs[0].root.panes()[count / 2 + 1]);
        assert_eq!(geometry(&restored), before);
    }
}

#[test]
fn tabs_splits_profiles_folders_and_buffers_survive_a_restart() {
    let (mut a, mut g) = app();
    a.open_default_tab();
    a.focused_terminal().unwrap().lock().feed(b"\x1b]7;file://pc/D:/work\x07hello from before\r\nsecond line\r\n");
    a.on_event(Event::Key { key: Key::Char('S'), mods: Mods { ctrl: true, shift: true, ..Mods::NONE }, pressed: true });
    let b = a.profiles()[1].clone();
    a.open_tab(b);
    a.activate(0);
    a.frame(&mut g, false);
    a.take_effects();

    let state = SessionState { windows: vec![a.snapshot()], recent_folders: vec!["D:/work".into()], ..SessionState::default() };
    let text = state.to_text();
    assert!(!text.contains("needle"));
    let parsed = SessionState::parse(&text).unwrap();
    assert_eq!(parsed.to_text(), text);
    assert!(!text.contains("workspace"));
    assert_eq!(parsed.recent_folders, ["D:/work"]);
    assert!(SessionState::parse(r#"{"recent":[]}"#).unwrap().recent_folders.is_empty());

    let (mut fresh, mut g2) = app();
    assert!(fresh.restore(&parsed.windows[0]));
    assert_eq!(fresh.tab_count(), 2);
    fresh.frame(&mut g2, false);
    assert_eq!(fresh.layout.panes.len(), 2, "the split comes back");
    let launched = spawns(&fresh.take_effects());
    assert_eq!(launched.len(), 2);
    assert!(launched.iter().all(|l| l.2.as_deref() == Some(r"D:\work")), "{launched:?}");
    {
        let mut t = fresh.panes.get(&fresh.layout.panes[0].0).unwrap().terminal.lock();
        assert_eq!(t.screen_text(), "");
        t.feed(b"prompt>");
        assert_eq!(t.screen_text(), "prompt>");
        assert_eq!(t.prompt_line().0, "prompt>");
        assert_eq!(t.history(), 2);
    }
    let pane = fresh.layout.panes[0];
    fresh.on_event(Event::MouseMove { x: pane.1.x + 20.0, y: pane.1.y + 40.0 });
    fresh.on_event(Event::Wheel { dx: 0.0, dy: 1.0 });
    assert_eq!(fresh.terminal(pane.0).unwrap().lock().screen_text(), "hello from before\nsecond line\nprompt>");
    fresh.activate(1);
    fresh.frame(&mut g2, false);
    let tab_b = spawns(&fresh.take_effects());
    assert_eq!(tab_b[0].0, "b.exe");
    assert_eq!(tab_b[0].1, ["-x"]);
}

#[test]
fn accepted_state_reparses() {
    for text in [r#"{}"#, r#"{"windows":[{"active":1,"workspaces":[{"name":"dev","tabs":[]}]}],"recent":["local:a"],"recent_folders":["D:/work"]}"#] {
        let state = SessionState::parse(text).unwrap();
        assert_eq!(SessionState::parse(&state.to_text()).unwrap(), state);
    }
}

#[test]
fn garbage_or_empty_state_restores_nothing() {
    assert!(SessionState::parse("not json").is_none());
    let (mut a, _) = app();
    assert!(!a.restore(&WindowState::default()));
    assert_eq!(a.tab_count(), 0);
}

fn palette_pick(app: &mut App, value: &str) {
    use crate::keymap::Action;
    app.run(Action::CommandSelector);
    let overlay = app.overlay.as_mut().unwrap();
    let row = overlay.shown.iter().position(|(i, _)| overlay.items[*i].value == value).unwrap();
    overlay.select(row);
    app.on_event(Event::Key { key: Key::Enter, mods: Mods::NONE, pressed: true });
}

fn type_workspace_name(app: &mut App, name: &str) {
    for character in name.chars() {
        app.on_event(Event::Char(character));
    }
    app.on_event(Event::Key { key: Key::Enter, mods: Mods::NONE, pressed: true });
}

fn switch_workspace(app: &mut App, name: &str) {
    palette_pick(app, "switch-workspace");
    let overlay = app.overlay.as_mut().unwrap();
    let row = overlay.shown.iter().position(|(i, _)| overlay.items[*i].label == name).unwrap();
    overlay.select(row);
    app.on_event(Event::Key { key: Key::Enter, mods: Mods::NONE, pressed: true });
}

#[test]
fn workspace_palette_preserves_the_live_split_focus_and_scrollback() {
    use crate::keymap::Action;
    let (mut app, mut gfx) = app();
    app.open_default_tab();
    app.run(Action::SplitRight);
    app.frame(&mut gfx, false);
    let focused = app.focused_pane().unwrap();
    let terminal = app.focused_terminal().unwrap();
    for line in 0..120 {
        terminal.lock().feed(format!("line {line}\r\n").as_bytes());
    }
    terminal.lock().scroll(aster_vt::Scroll::Delta(25));
    assert_eq!(terminal.lock().display_offset(), 25);
    let split = app.tabs[0].root.clone();
    app.set_pane_host_id(focused, Some(8));
    app.take_effects();

    palette_pick(&mut app, "new-workspace");
    type_workspace_name(&mut app, "Build");
    assert_eq!(app.tab_count(), 0);
    app.open_tab(Profile { name: "Remote".into(), ssh: Some("ann@server".into()), ..Default::default() });
    app.frame(&mut gfx, false);
    let remote = app.focused_pane().unwrap();
    let remote_terminal = app.focused_terminal().unwrap();
    app.take_effects();

    switch_workspace(&mut app, "Default workspace");
    app.frame(&mut gfx, false);
    assert_eq!(app.tabs[0].root, split);
    assert_eq!(app.focused_pane(), Some(focused));
    assert!(Arc::ptr_eq(&terminal, &app.focused_terminal().unwrap()));
    assert_eq!(terminal.lock().display_offset(), 25);
    assert_eq!(app.pane_host_id(focused), Some(8));
    assert!(!app.take_effects().iter().any(|effect| matches!(effect, Effect::Spawn { .. } | Effect::Kill { .. })));
    switch_workspace(&mut app, "Build");
    app.frame(&mut gfx, false);
    assert_eq!(app.focused_pane(), Some(remote));
    assert!(Arc::ptr_eq(&remote_terminal, &app.focused_terminal().unwrap()));
    assert!(!app.take_effects().iter().any(|effect| matches!(effect, Effect::Spawn { .. } | Effect::Kill { .. })));
}

#[test]
fn an_empty_active_workspace_restores_alongside_hidden_host_ids() {
    let (mut original, _) = app();
    original.open_default_tab();
    original.set_pane_host_id(original.focused_pane().unwrap(), Some(100));
    palette_pick(&mut original, "rename-workspace");
    type_workspace_name(&mut original, "Ops");
    palette_pick(&mut original, "new-workspace");
    type_workspace_name(&mut original, "Build");
    let state = SessionState { windows: vec![original.session_checkpoint()], ..SessionState::default() };
    let parsed = SessionState::parse(&state.to_text()).unwrap();
    let mut tabs = parsed.windows[0].all_tabs();
    let NodeState::Pane(pane) = &tabs.next().unwrap().root else { panic!("expected a pane") };
    assert_eq!(pane.host_id, Some(100));
    assert!(tabs.next().is_none());
    let (mut restored, mut gfx) = app();
    let mut config = Config::default();
    config.terminal.persistent_sessions = true;
    restored.set_config(config);
    assert!(restored.restore(&parsed.windows[0]));
    assert_eq!(restored.tab_count(), 0);
    restored.frame(&mut gfx, false);
    let spawned = restored.take_effects().into_iter().find_map(|effect| match effect {
        Effect::Spawn { pane, .. } => Some(pane),
        _ => None,
    }).unwrap();
    assert_eq!(restored.pane_host_id(spawned), Some(100));
    switch_workspace(&mut restored, "Ops");
    assert_eq!(restored.focused_pane(), Some(spawned));
    switch_workspace(&mut restored, "Build");
    assert_eq!(restored.tab_count(), 0);
}

#[test]
fn a_hidden_exit_removes_its_pane_and_close_kills_remaining_hidden_sessions() {
    use crate::keymap::Action;
    let (mut app, _) = app();
    app.open_default_tab();
    let survivor = app.focused_pane().unwrap();
    app.set_pane_host_id(survivor, Some(9));
    app.run(Action::SplitRight);
    let exiting = app.focused_pane().unwrap();
    palette_pick(&mut app, "new-workspace");
    type_workspace_name(&mut app, "Build");

    app.exited(exiting, Some(0));
    assert!(app.terminal(exiting).is_none());
    assert_eq!(app.tab_count(), 0);
    switch_workspace(&mut app, "Default workspace");
    assert_eq!(app.tabs[0].root, Node::Leaf(survivor));
    assert_eq!(app.focused_pane(), Some(survivor));
    switch_workspace(&mut app, "Build");
    app.run(Action::CloseWindow);
    let effects = app.take_effects();
    assert!(effects.iter().any(|effect| matches!(effect, Effect::Kill { pane, host_id: Some(9) } if *pane == survivor)));
    assert!(effects.iter().any(|effect| matches!(effect, Effect::Close)));
    assert!(app.terminal(survivor).is_none());
}

#[test]
fn closing_the_last_visible_tab_keeps_other_workspaces_and_window_close_checks_them() {
    use crate::keymap::Action;
    let (mut app, _) = app();
    let mut config = Config::default();
    config.terminal.close_window_with_last_tab = true;
    app.set_config(config);
    app.open_tab(Profile { name: "Remote".into(), ssh: Some("ann@server".into()), ..Default::default() });
    let remote = app.focused_pane().unwrap();
    palette_pick(&mut app, "new-workspace");
    type_workspace_name(&mut app, "Build");
    app.open_default_tab();
    app.run(Action::CloseTab);
    assert_eq!(app.tab_count(), 0);
    assert!(!app.take_effects().iter().any(|effect| matches!(effect, Effect::Close)));

    app.run(Action::CloseWindow);
    let confirm = app.close_confirm().unwrap();
    assert!(confirm.ssh);
    assert_eq!(confirm.programs, ["Remote"]);
    app.on_event(Event::Key { key: Key::Escape, mods: Mods::NONE, pressed: true });
    assert!(app.terminal(remote).is_some());
}

#[test]
fn last_tab_closes_the_window_when_other_workspaces_are_empty() {
    use crate::keymap::Action;
    let (mut app, _) = app();
    let mut config = Config::default();
    config.terminal.close_window_with_last_tab = true;
    app.set_config(config);
    palette_pick(&mut app, "new-workspace");
    type_workspace_name(&mut app, "Build");
    app.open_default_tab();
    app.run(Action::CloseTab);
    assert!(app.take_effects().iter().any(|effect| matches!(effect, Effect::Close)));
    let snapshot = app.session_snapshot();
    assert_eq!(snapshot.workspace.as_deref(), Some("Build"));
    assert_eq!(snapshot.workspaces.len(), 1);
    assert!(snapshot.all_tabs().next().is_none());
}

#[test]
fn background_activity_notifications_reopen_their_workspace() {
    use std::time::{Duration, Instant};
    let (mut app, _) = app();
    let mut config = Config::default();
    config.notifications.activity = true;
    config.notifications.activity_silence_seconds = 1;
    app.set_config(config);
    app.open_default_tab();
    let pane = app.focused_pane().unwrap();
    palette_pick(&mut app, "new-workspace");
    type_workspace_name(&mut app, "Build");
    app.take_effects();
    app.terminal(pane).unwrap().lock().feed(b"new output");
    app.poll_background_activity(Instant::now() + Duration::from_secs(2));
    let key = app.take_effects().into_iter().find_map(|effect| match effect {
        Effect::Notify(notification) => Some(notification.target),
        _ => None,
    }).unwrap();
    app.on_event(Event::NotificationClicked(key));
    assert_eq!(app.focused_pane(), Some(pane));
}

#[test]
fn checkpoint_keeps_host_ids_and_restores_saved_text_only_on_fallback() {
    let (mut original, _) = app();
    original.open_default_tab();
    let pane = original.focused_pane().unwrap();
    original.set_pane_host_id(pane, Some(u64::MAX));
    original.terminal(pane).unwrap().lock().feed(b"saved text");
    let checkpoint = original.session_checkpoint();
    let NodeState::Pane(p) = &checkpoint.tabs[0].root else { panic!("expected a pane") };
    assert_eq!(p.host_id, Some(u64::MAX));
    assert!(p.buffer.is_empty());

    let text = SessionState { windows: vec![original.snapshot()], ..SessionState::default() }.to_text();
    let state = SessionState::parse(&text).unwrap();
    for reattached in [false, true] {
        let (mut restored, _) = app();
        let mut config = Config::default();
        config.terminal.persistent_sessions = true;
        restored.set_config(config);
        assert!(restored.restore(&state.windows[0]));
        let pane = restored.focused_pane().unwrap();
        assert_eq!(restored.pane_host_id(pane), Some(u64::MAX));
        assert_eq!(restored.terminal(pane).unwrap().lock().screen_text(), "");
        restored.finish_pane_restore(pane, reattached);
        let mut terminal = restored.terminal(pane).unwrap().lock();
        assert_eq!(terminal.screen_text(), "");
        assert_eq!(terminal.history(), usize::from(!reattached));
        terminal.scroll(aster_vt::Scroll::Top);
        assert_eq!(terminal.screen_text(), if reattached { "" } else { "saved text" });
    }
}

#[test]
fn saved_host_ids_launch_in_inactive_tabs_during_restore() {
    let (mut original, _) = app();
    original.open_default_tab();
    original.set_pane_host_id(original.focused_pane().unwrap(), Some(10));
    original.open_tab(original.profiles()[1].clone());

    let (mut restored, mut gfx) = app();
    let mut config = Config::default();
    config.terminal.persistent_sessions = true;
    restored.set_config(config);
    assert!(restored.restore(&original.snapshot()));
    restored.frame(&mut gfx, false);
    let launches = spawns(&restored.take_effects());
    assert_eq!(launches.iter().map(|(command, _, _)| command.as_str()).collect::<Vec<_>>(), ["a.exe", "b.exe"]);
}

#[test]
fn saved_layout_reopens_the_tree_with_current_profiles_and_leaf_folders() {
    use crate::keymap::Action;
    let (mut a, mut gfx) = app();
    a.open_default_tab();
    a.run(Action::ProfileSelector);
    a.overlay.as_mut().unwrap().insert("Shell B");
    a.on_event(Event::Key { key: Key::Enter, mods: Mods { ctrl: true, ..Mods::NONE }, pressed: true });
    a.run(Action::SplitBottom);
    let ids = a.tabs[0].root.panes();
    for (id, dir) in ids.iter().zip([r"D:\one", r"D:\two", r"D:\three"]) {
        a.terminal(*id).unwrap().lock().set_cwd(Some(dir.into()));
    }
    a.tabs[0].root.set_ratio(&[], 0.35);
    a.run(Action::SaveLayout);
    let text = a.config.to_text();
    assert!(!text.contains("buffer ="));
    let mut config = Config::parse(&text).unwrap();
    let saved = config.profiles.last().unwrap().clone();
    let pick = a.profile_picks().into_iter().find(|p| p.value == saved.id).unwrap();
    assert_eq!((pick.badge.as_str(), pick.hint.as_str()), ("▦", "Layout"));
    let (mut b, _) = app();
    config.profile_defaults.entry("local".into()).or_default().env.insert("NEW".into(), "yes".into());
    b.set_config(config);
    b.open_tab(saved);
    b.frame(&mut gfx, false);
    let effects = b.take_effects();
    let dirs: Vec<_> = effects.iter().filter_map(|e| match e {
        Effect::Spawn { launch, .. } => { assert_eq!(launch.env["NEW"], "yes"); launch.cwd.as_deref() }
        _ => None,
    }).collect();
    assert_eq!(dirs, [r"D:\one", r"D:\two", r"D:\three"]);
    let programs = spawns(&effects).into_iter().map(|(program, _, _)| program).collect::<Vec<_>>();
    assert_eq!(programs, ["a.exe", "b.exe", "b.exe"]);
    assert!(matches!(&b.tabs[0].root, Node::Split { axis: Axis::Horizontal, ratio, b, .. } if (*ratio - 0.35).abs() < 1e-6 && matches!(**b, Node::Split { axis: Axis::Vertical, .. })));
}

#[test]
fn layouts_with_a_missing_leaf_leave_the_existing_tab_intact() {
    let (mut a, _) = app();
    a.open_default_tab();
    let old = a.focused_pane();
    let leaf = |id: &str| Box::new(ProfileLayout::Pane { options: Default::default(), profile: id.into(), cwd: None });
    let layout = ProfileLayout::Split { options: Default::default(), expanded: None, vertical: false, ratio: 0.5, a: leaf("local:a"), b: leaf("missing") };
    a.open_tab(Profile { layout: Some(layout), ..Default::default() });
    assert_eq!((a.tab_count(), a.panes.len(), a.focused_pane()), (1, 1, old));
    assert!(a.tab_toast.as_ref().unwrap().text.contains("missing"));
}

#[test]
fn restored_sessions_resolve_defaults_against_the_new_configuration() {
    let (mut a, _) = app();
    a.set_config(Config::parse("[profile-defaults.local.env]\nVERSION='first'").unwrap());
    a.open_default_tab();
    let snapshot = a.snapshot();
    let (mut b, _) = app();
    b.set_config(Config::parse("[profile-defaults.local.env]\nVERSION='second'").unwrap());
    assert!(b.restore(&snapshot));
    assert_eq!(b.panes[&b.tabs[0].focus].pending.as_ref().unwrap().env["VERSION"], "second");
}

#[test]
fn a_split_remembers_the_folder_it_inherited_before_the_shell_reports_one() {
    let (mut a, mut g) = app();
    a.open_default_tab();
    a.focused_terminal().unwrap().lock().feed(b"\x1b]7;file://pc/D:/work\x07");
    a.on_event(Event::Key { key: Key::Char('D'), mods: Mods { ctrl: true, shift: true, ..Mods::NONE }, pressed: true });
    a.frame(&mut g, false);
    let state = a.snapshot();
    let NodeState::Split { b, .. } = &state.tabs[0].root else { panic!("split") };
    let NodeState::Pane(p) = b.as_ref() else { panic!("pane") };
    assert_eq!(p.cwd.as_deref(), Some(r"D:\work"));
}

#[test]
fn rapid_launches_spawn_every_requested_pane_once_across_frame_batches() {
    for batches in [&[1, 1, 1, 1, 1][..], &[2, 2, 1], &[5]] {
        let (mut a, mut g) = app();
        let mut requested = Vec::new();
        let mut started = Vec::new();
        for &count in batches.iter().chain([0].iter()) {
            for _ in 0..count {
                let arg = requested.len().to_string();
                a.run_command(&["tool".into(), arg.clone()], None);
                requested.push((a.focused_pane().unwrap(), vec![arg]));
            }
            a.frame(&mut g, false);
            started.extend(a.take_effects().into_iter().filter_map(|e| match e {
                Effect::Spawn { pane, launch, .. } => Some((pane, launch.args)),
                _ => None,
            }));
            assert_eq!(started, requested, "{batches:?}");
        }
    }
}

#[test]
fn rapid_launches_include_inactive_profiles_but_skip_paused_and_closed_panes() {
    let (mut a, mut g) = app();
    a.open_default_tab();
    let first = a.focused_pane().unwrap();
    a.run_task(&["paused".into()], None, true);
    a.open_default_tab();
    a.close_tab(a.active);
    assert!(a.open_named_profile("local:b"));
    let last = a.focused_pane().unwrap();
    a.frame(&mut g, false);
    let started: Vec<_> = a.take_effects().into_iter().filter_map(|e| match e {
        Effect::Spawn { pane, .. } => Some(pane),
        _ => None,
    }).collect();
    assert_eq!(started, [first, last]);
}

#[test]
fn private_layout_and_split_mark_each_launch_before_session_capture() {
    let (mut a, _) = app();
    let leaf = |profile: &str| Box::new(ProfileLayout::Pane { profile: profile.into(), cwd: None, options: Default::default() });
    let layout = ProfileLayout::Split { vertical: true, ratio: 0.5, expanded: None, options: Default::default(), a: leaf("local:a"), b: leaf("local:b") };
    a.open_tab(Profile { private: true, layout: Some(layout), ..Default::default() });
    a.split_with(crate::panes::Side::Right, a.find_profile("local:b").unwrap());
    assert_eq!(a.panes.len(), 3);
    assert!(a.panes.values().all(|p| p.profile.private && p.pending.as_ref().unwrap().private));
    assert!(a.snapshot().tabs.is_empty());
    assert!(a.cli_panes().is_empty());
    assert!(!a.find_profile("local:b").unwrap().private);
}

#[test]
fn rapid_launches_start_splits_even_after_tab_switch_or_window_transfer() {
    let (mut a, mut g) = app();
    let (mut b, mut other) = app();
    a.open_default_tab();
    let first = a.focused_pane().unwrap();
    let split = a.cli_split(first, true, None, &["tool".into(), "split".into()]).unwrap();
    a.run_command(&["tool".into(), "moved".into()], None);
    let moved = a.focused_pane().unwrap();
    assert!(a.move_live_pane(moved, &mut b));
    a.open_default_tab();
    b.open_default_tab();
    for _ in 0..2 {
        a.frame(&mut g, false);
        b.frame(&mut other, false);
    }
    let started = |a: &mut App| a.take_effects().into_iter().filter_map(|e| match e {
        Effect::Spawn { pane, launch, .. } if pane == moved || pane == split => Some((pane, launch.args)),
        _ => None,
    }).collect::<Vec<_>>();
    assert_eq!(started(&mut a), [(split, vec![String::from("split")])]);
    assert_eq!(started(&mut b), [(moved, vec![String::from("moved")])]);
}

#[test]
fn session_tail_inherits_mask() {
    for marked in [false, true] {
        let (mut a, _) = app();
        a.open_default_tab();
        a.secret_patterns = Some(Arc::new(crate::secret_mask::Patterns::compile(&[]).0));
        let terminal = a.focused_terminal().unwrap();
        let mut vt = terminal.lock();
        if marked { vt.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07print\r\n\x1b]133;C\x07"); }
        vt.feed(b"-----BEGIN PRIVATE KEY-----\r\n");
        vt.feed(&b"QkJC\r\n".repeat(BUFFER_LINES + 3));
        vt.feed(b"-----END PRIVATE KEY-----\r\nvisible");
        if marked { vt.feed(b"\x1b]133;D;0\x07"); }
        drop(vt);
        let mut window = a.snapshot();
        window.closed.push(a.tab_state(0).unwrap());
        let serialized = SessionState { windows: vec![window], ..Default::default() }.to_text();
        assert!(!serialized.contains("QkJC"));
        assert_eq!(serialized.matches("visible").count(), 2);
    }
}

#[test]
fn a_reopened_tab_starts_on_a_clean_screen_with_its_history_above() {
    let (mut a, mut g) = app();
    a.open_default_tab();
    a.frame(&mut g, false);
    a.take_effects();
    a.focused_terminal().unwrap().lock().feed(b"first old line\r\nsecond old line\r\nprompt>");
    a.closed_tabs.push(a.tab_state(0).unwrap());
    a.reopen_closed_tab(0);
    a.frame(&mut g, false);
    assert_eq!(spawns(&a.take_effects()).len(), 1);
    let shared = a.focused_terminal().unwrap();
    let mut terminal = shared.lock();
    assert_eq!(terminal.screen_text(), "");
    terminal.feed(b"new>");
    assert_eq!(terminal.screen_text(), "new>");
    assert_eq!(terminal.history(), 3);
    terminal.scroll(aster_vt::Scroll::Top);
    assert!(terminal.screen_text().starts_with("first old line\nsecond old line\nprompt>"));
}

#[test]
fn closed_history_without_layout_and_inactive_space() {
    let (mut a, _) = app();
    a.config.terminal.remember_closed_tabs = true;
    a.open_default_tab();
    a.tabs[0].title = Some("previous".into());
    a.closed_tabs.push(a.tab_state(0).unwrap());
    let mut inactive = a.replace_workspace(crate::workspaces::Workspace { name: Some("current".into()), ..Default::default() });
    inactive.tabs.clear();
    a.workspaces.push(inactive);
    let state = SessionState { windows: vec![a.snapshot()], ..Default::default() };
    let serialized = state.to_text();
    assert!(serialized.contains("previous"));
    let window = SessionState::parse(&serialized).unwrap().windows.remove(0);
    let (mut b, _) = app();
    b.config.terminal.remember_closed_tabs = true;
    b.restore(&window);
    assert_eq!(b.workspaces[0].closed_tabs[0].title.as_deref(), Some("previous"));
    b.config.terminal.remember_closed_tabs = false;
    assert!(!SessionState { windows: vec![b.snapshot()], ..Default::default() }.to_text().contains("previous"));
}

#[test]
fn pending_history_stops_after_ten_successful_snapshots() {
    let (mut a, _) = app();
    a.config.terminal.remember_closed_tabs = true;
    a.config.terminal.undo_close_seconds = 30;
    for _ in 0..17 { a.open_default_tab(); }
    for i in 0..16 {
        let id = a.tabs[0].focus;
        a.set_pane_pid(id, 17);
        a.tabs[0].title = Some(i.to_string());
        a.panes.get_mut(&id).unwrap().restore_buffer = Some(vec!["x".repeat(4096)].into());
        a.close_user_tab(0);
    }
    for i in 1..64 { a.workspaces.push(crate::workspaces::Workspace { name: Some(i.to_string()), ..Default::default() }); }
    crate::undo_close::PENDING_VISITS.set(0);
    CAPTURED_BYTES.set(0);
    let state = a.snapshot();
    assert_eq!(crate::undo_close::PENDING_VISITS.get(), 16);
    assert_eq!(state.closed.len(), 10);
    assert_eq!(state.closed[0].title.as_deref(), Some("6"));
    assert_eq!(CAPTURED_BYTES.get(), 40960);
}

#[test]
fn session_tail_masks_evicted_pem_header() {
    for scrollback in [100, 1100] {
        let (mut a, _) = app();
        a.open_default_tab();
        a.secret_patterns = Some(Arc::new(crate::secret_mask::Patterns::compile(&[]).0));
        let terminal = a.focused_terminal().unwrap();
        let mut vt = terminal.lock();
        vt.set_options(aster_vt::Options { scrollback, ..Default::default() });
        vt.feed(b"-----BEGIN PRIVATE KEY-----\r\n");
        vt.feed(&b"QkJC\r\n".repeat(scrollback + 80));
        vt.feed(b"-----END PRIVATE KEY-----\r\nvisible");
        drop(vt);
        let mut window = a.snapshot();
        window.closed.push(a.tab_state(0).unwrap());
        let serialized = SessionState { windows: vec![window], ..Default::default() }.to_text();
        assert!(!serialized.contains("QkJC"));
        assert_eq!(serialized.matches("visible").count(), 2);
    }
}

#[test]
fn session_tail_without_checkpoints_preserves_plain_history() {
    let (mut a, _) = app();
    a.open_default_tab();
    let terminal = a.focused_terminal().unwrap();
    let mask = crate::secret_mask::Patterns::compile(&[]).0;
    terminal.lock().feed(&b"ok\r\n".repeat(999));
    for suffix in [b"".as_slice(), b"\x1b]133;A\x07", &b"ok\r\n".repeat(4000)] {
        terminal.lock().feed(suffix);
        let lines = mask.saved_tail(&terminal, BUFFER_LINES);
        assert!(lines.iter().filter(|s| s.as_str() == "ok").count() >= 999);
    }
}

#[test]
fn closed_history_applies_new_mask_in_all_workspaces() {
    let (mut a, _) = app();
    a.config.terminal.remember_closed_tabs = true;
    a.open_default_tab();
    a.focused_terminal().unwrap().lock().feed(b"token=ABCD custom_value");
    a.closed_tabs.push(a.tab_state(0).unwrap());
    let inactive = a.replace_workspace(crate::workspaces::Workspace { name: Some("current".into()), ..Default::default() });
    a.closed_tabs = inactive.closed_tabs.clone();
    a.workspaces.push(inactive);
    let mut config = a.config.clone();
    config.privacy.mask_secrets = crate::config::MaskSecrets::CopiesAndExports;
    a.set_config(config.clone());
    config.privacy.secret_patterns.push("custom_value".into());
    a.set_config(config);
    let state = SessionState { windows: vec![a.snapshot()], ..Default::default() }.to_text();
    assert!(!state.contains("ABCD") && !state.contains("custom_value"));
}

#[test]
fn pending_closes_follow_workspace_names_and_deletion() {
    for old in [None, Some("A".to_owned())] {
        let (mut a, _) = app();
        a.workspace = old.clone();
        a.config.terminal.remember_closed_tabs = true;
        a.config.terminal.undo_close_seconds = 30;
        a.open_default_tab();
        a.open_default_tab();
        a.set_pane_pid(a.tabs[0].focus, 17);
        a.tabs[0].title = Some("closed".into());
        a.close_user_tab(0);
        a.submit_workspace_name(true, "B");
        assert_eq!(a.snapshot().closed.len(), 1);
        let inactive = a.replace_workspace(crate::workspaces::Workspace { name: old, ..Default::default() });
        a.workspaces.push(inactive);
        let state = a.snapshot();
        assert_eq!(state.workspaces[0].closed.len(), 1);
        assert!(state.closed.is_empty());
        a.expire_closed(a.clock() + std::time::Duration::from_secs(31));
        assert_eq!(a.workspaces[0].closed_tabs[0].title.as_deref(), Some("closed"));
        a.switch_workspace(0);
        a.set_pane_pid(a.tabs[0].focus, 18);
        a.close_user_tab(0);
        a.switch_workspace(0);
        a.delete_workspace(Some("B"));
        a.submit_workspace_name(false, "B");
        assert!(a.snapshot().closed.is_empty());
    }
}

#[test]
fn closing_snapshot_moves_history_and_retries_without_copy() {
    let (mut a, _) = app();
    a.config.terminal.remember_closed_tabs = true;
    a.config.terminal.undo_close_seconds = 30;
    a.open_default_tab();
    a.open_default_tab();
    let id = a.tabs[0].focus;
    a.set_pane_pid(id, 17);
    a.panes.get_mut(&id).unwrap().restore_buffer = Some(vec!["x".repeat(1 << 20)].into());
    a.close_user_tab(0);
    let initial = a.snapshot();
    let storage = |state: &WindowState| {
        let NodeState::Pane(pane) = &state.closed[0].root else { panic!() };
        assert_eq!(pane.buffer[0].len(), 1 << 20);
        pane.buffer[0].as_ptr()
    };
    let buffer = storage(&initial);
    a.closing = Some(initial);
    assert_ne!(storage(&a.session_snapshot()), buffer);
    let rejected = a.take_closing_snapshot().unwrap();
    assert_eq!(storage(&rejected), buffer);
    assert!(a.take_closing_snapshot().is_none());
    a.return_closing_snapshot(rejected);
    assert_eq!(storage(&a.take_closing_snapshot().unwrap()), buffer);
}

#[test]
fn session_snapshot_preserves_markers_and_masks_command_metadata() {
    for masked in [false, true] {
        let (mut a, _) = app();
        a.open_default_tab();
        if masked {
            let mut config = a.config.clone();
            config.privacy.mask_secrets = crate::config::MaskSecrets::CopiesAndExports;
            config.privacy.secret_patterns = vec!["sensitive".into()];
            a.set_config(config);
        }
        let terminal = a.focused_terminal().unwrap();
        let mut vt = terminal.lock();
        vt.resize(aster_vt::Size::new(13, 8));
        vt.feed("\x1b]133;A\x07$ \x1b]133;B\x07sensitive\r\n\x1b]133;C\x07界a\u{301} sensitive output\r\n\x1b]133;D;0\x07\x1b]133;A\x07".as_bytes());
        let expected = if let Some(mask) = &a.secret_patterns {
            mask.mask_saved_lines(vt.saved_tail_with(BUFFER_LINES, |text| std::borrow::Cow::Owned(mask.redact(text))))
        } else { vt.saved_tail(BUFFER_LINES) };
        drop(vt);
        let window = a.snapshot();
        let NodeState::Pane(pane) = &window.tabs[0].root else { panic!() };
        assert_eq!(pane.buffer, expected);
        let text = pane.buffer.join("\n");
        assert!(text.contains("界a\u{301}"));
        assert!(text.contains("133;C;aster="));
        assert_eq!(text.contains("sensitive"), !masked);
        assert_eq!(text.contains("73656e736974697665"), !masked);
    }
}

#[test]
fn files_written_by_0_20_1_read_back_unchanged() {
    let text = include_str!("fixtures/session-0.20.1.json");
    let state = SessionState::parse(text).unwrap();
    assert_eq!(state.to_text(), text.trim_end());
    let (mut restored, _) = app();
    restored.config.terminal.remember_closed_tabs = true;
    restored.config.terminal.persistent_sessions = true;
    assert!(restored.restore(&state.windows[0]));
    let mut again = SessionState { windows: vec![restored.snapshot()], recent: state.recent.clone(), recent_folders: state.recent_folders.clone() };
    assert!(again.windows[0].workspaces[0].info.color.is_some());
    again.windows[0].workspaces[0].info.color = None;
    assert_eq!(again.to_text(), text.trim_end());

    let text = include_str!("fixtures/layouts-0.20.1.toml");
    let saved: toml::Value = toml::from_str(text).unwrap();
    let written: toml::Value = toml::from_str(&Config::parse(text).unwrap().to_text()).unwrap();
    for key in ["profiles", "snapshots"] { assert_eq!(written[key], saved[key], "{key}"); }
}

#[cfg(windows)]
#[test]
fn restored_administrator_panes_start_without_elevation_and_say_so() {
    let mut own = Profile::new("custom:own", "Own", "own.exe", &[]);
    own.admin = Some(true);
    let sources = [("", own), ("[profile-defaults.local]\nadmin = true\n", Profile::new("custom:own", "Own", "own.exe", &[]))];
    for (defaults, profile) in sources {
        for hosted in [false, true] {
            let config = || Config::parse(&format!("{defaults}[terminal]\npersistent-sessions = {hosted}\n")).unwrap();
            let (mut a, mut gfx) = app();
            a.set_config(config());
            a.open_tab(profile.clone());
            let pane = a.focused_pane().unwrap();
            if hosted { a.set_pane_host_id(pane, Some(10)); }
            assert!(a.panes[&pane].pending.as_ref().unwrap().elevated);
            a.terminal(pane).unwrap().lock().feed(b"saved text");
            let state = a.snapshot();
            let (mut b, _) = app();
            b.set_config(config());
            assert!(b.restore(&state));
            b.frame(&mut gfx, false);
            let pane = b.focused_pane().unwrap();
            let elevated: Vec<_> = b.take_effects().iter().filter_map(|e| if let Effect::Spawn { launch, .. } = e { Some(launch.elevated) } else { None }).collect();
            assert_eq!(elevated, [false]);
            if hosted { b.finish_pane_restore(pane, false); }
            assert!(!b.panes[&pane].profile.elevated);
            assert!(!b.title_for_tab(&b.tabs[0]).contains("Administrator"));
            let shown = b.terminal(pane).unwrap().lock().screen_text();
            assert_eq!(shown, "[Restored without administrator rights]");
            assert_eq!(b.panes[&pane].source_profile, profile);
        }
    }
}

#[cfg(windows)]
#[test]
fn a_reattached_shell_shows_no_elevation_notice() {
    let (mut a, _) = app();
    a.open_default_tab();
    a.set_pane_host_id(a.focused_pane().unwrap(), Some(10));
    let state = a.snapshot();
    let (mut b, mut gfx) = app();
    b.set_config(Config::parse("[profile-defaults.local]\nadmin = true\n[terminal]\npersistent-sessions = true\n").unwrap());
    assert!(b.restore(&state));
    b.frame(&mut gfx, false);
    let pane = b.focused_pane().unwrap();
    assert!(!b.panes[&pane].retry_launch.as_ref().unwrap().elevated);
    b.finish_pane_restore(pane, true);
    b.finish_pane_restore(pane, false);
    assert_eq!(b.terminal(pane).unwrap().lock().screen_text(), "");
}

#[cfg(windows)]
#[test]
fn reopening_a_closed_administrator_tab_keeps_its_rights() {
    let (mut a, _) = app();
    let mut profile = Profile::new("custom:own", "Own", "own.exe", &[]);
    profile.admin = Some(true);
    a.open_default_tab();
    a.open_tab(profile);
    let state = a.snapshot().tabs.remove(1);
    let root = a.build(&state.root);
    assert!(a.panes[&root.panes()[0]].pending.as_ref().unwrap().elevated);
}

#[test]
fn a_restored_administrator_tab_says_that_it_lost_its_rights() {
    use crate::keymap::Action;
    const NOTICE: &str = "[Restored without administrator rights]";
    for action in [Action::NewAdminTab, Action::DuplicateAsAdmin] {
        let (mut a, mut gfx) = app();
        a.set_can_elevate(true);
        a.open_default_tab();
        a.run(action);
        assert!(a.panes[&a.focused_pane().unwrap()].profile.elevated);
        let saved = SessionState { windows: vec![a.snapshot()], ..Default::default() }.to_text();
        let first = SessionState::parse(&saved).unwrap().windows.remove(0);
        let (mut hidden, _) = app();
        assert!(hidden.restore(&first));
        for state in [first, hidden.snapshot()] {
            let (mut b, _) = app();
            assert!(b.restore(&state));
            b.frame(&mut gfx, false);
            let pane = b.focused_pane().unwrap();
            assert!(!b.panes[&pane].profile.elevated);
            assert_eq!(b.terminal(pane).unwrap().lock().screen_text(), NOTICE);
            assert!(!SessionState { windows: vec![b.snapshot()], ..Default::default() }.to_text().contains("\"elevated\""));
        }
        let tab = a.snapshot().tabs.remove(1);
        let pane = a.build(&tab.root).panes()[0];
        assert!(!a.panes[&pane].profile.elevated);
        a.panes.get_mut(&pane).unwrap().restore_history();
        assert_eq!(a.terminal(pane).unwrap().lock().screen_text(), NOTICE);
    }
}

#[test]
fn saved_layouts_keep_pane_names_and_the_focused_pane() {
    use crate::keymap::Action;
    let (mut a, _) = app();
    a.open_default_tab();
    a.run(Action::SplitRight);
    a.run(Action::SplitBottom);
    let ids = a.tabs[0].root.panes();
    a.panes.get_mut(&ids[0]).unwrap().name = Some("server".into());
    a.tabs[0].focus = ids[1];
    a.run(Action::SaveLayout);
    let saved = Config::parse(&a.config.to_text()).unwrap().profiles.pop().unwrap();
    let (config, mut snapshot) = a.build_window_snapshot("Desk", None);
    let captured = Profile { layout: Some(snapshot.tabs.remove(0).layout), ..Default::default() };
    for (profile, config) in [(saved, a.config.clone()), (captured, config)] {
        let (mut b, _) = app();
        b.set_config(config);
        b.open_tab(profile);
        let ids = b.tabs[0].root.panes();
        let names: Vec<_> = ids.iter().map(|id| b.panes[id].name.as_deref()).collect();
        assert_eq!(names, [Some("server"), None, None]);
        assert_eq!(b.focused_pane(), Some(ids[1]));
    }
}
