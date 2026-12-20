use super::*;
use crate::app::Effect;
use crate::config::Config;
use crate::keymap::Action;
use crate::overlay::OverlayKind;
use crate::profile::Profile;
use std::sync::Arc;

fn app(config: Config) -> App {
    let mut a = App::new(config, vec![Profile::new("local:a", "A", "a.exe", &[]), Profile::new("local:b", "B", "b.exe", &[])], true, None, Arc::new(|| {}));
    a.set_viewport(1000, 700, 1.0);
    a
}

#[test]
fn a_snapshot_saves_every_tab_and_reopens_the_same_layout() {
    let mut a = app(Config::default());
    a.open_default_tab();
    a.run(Action::SplitRight);
    a.open_tab(Profile::new("local:b", "B", "b.exe", &[]));
    a.tabs[a.active].title = Some("logs".into());
    a.run(Action::SaveWindowSnapshot);
    assert_eq!(a.overlay.as_ref().map(|o| o.kind), Some(OverlayKind::SnapshotName));
    a.overlay.as_mut().unwrap().insert("Work");
    let value = a.overlay.as_ref().unwrap().selected_value().unwrap();
    a.choose(OverlayKind::SnapshotName, value);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::SaveConfig(_))));
    let snapshot = a.config.snapshots[0].clone();
    assert_eq!(snapshot.name, "Work");
    assert_eq!(snapshot.tabs.len(), 2);
    assert_eq!(snapshot.tabs[1].title.as_deref(), Some("logs"));
    assert!(matches!(snapshot.tabs[0].layout, ProfileLayout::Split { .. }));

    let mut b = app(a.config.clone());
    b.open_overlay(OverlayKind::Commands);
    b.choose(OverlayKind::Commands, format!("{OPEN}0"));
    assert_eq!(b.tabs.len(), 2);
    assert_eq!(b.tabs[0].root.panes().len(), 2);
    assert_eq!(b.tabs[1].title.as_deref(), Some("logs"));
}

#[test]
fn multi_window_snapshots_round_trip_and_reopen_each_window_with_its_tabs() {
    let mut first = app(Config::default());
    let mut other = app(Config::default());
    first.open_default_tab();
    other.open_default_tab();
    other.open_tab(Profile::new("local:b", "B", "b.exe", &[]));
    other.tabs[1].title = Some("logs".into());
    let (config, snapshot) = first.build_window_snapshot("Both", Some(vec![&other]));
    first.store_snapshot(config, snapshot);
    let restored = Config::parse(&first.config.to_text()).unwrap();
    let mut target = app(restored);
    target.open_snapshot(0);
    let windows: Vec<_> = target.take_effects().into_iter().filter_map(|effect| match effect {
        Effect::OpenSnapshotWindow(name, window) => Some((name, window)),
        _ => None,
    }).collect();
    assert_eq!(windows.len(), 2);
    assert_eq!(windows[0].1.tabs.len(), 1);
    let (name, window) = windows.into_iter().nth(1).unwrap();
    target.open_snapshot_tabs(&name, window.tabs);
    assert_eq!(target.tabs.len(), 2);
    assert_eq!(target.tabs[1].title.as_deref(), Some("logs"));
}

#[test]
fn legacy_window_snapshot_reads_without_windows_field() {
    let snapshot: WindowSnapshot = toml::from_str("name='Old'\ntabs=[]").unwrap();
    assert!(snapshot.windows.is_empty());
    assert_eq!(snapshot.name, "Old");
}

#[test]
fn saving_again_replaces_and_forgetting_removes_the_snapshot() {
    let mut a = app(Config::default());
    a.open_default_tab();
    a.save_snapshot("Work");
    a.open_tab(Profile::new("local:b", "B", "b.exe", &[]));
    a.save_snapshot("work");
    assert_eq!(a.config.snapshots.len(), 1);
    assert_eq!(a.config.snapshots[0].tabs.len(), 2);
    let picks: Vec<_> = a.snapshot_picks().map(|p| p.label).collect();
    assert_eq!(picks, ["Open window snapshot work", "Forget window snapshot work"]);
    a.open_overlay(OverlayKind::Commands);
    a.choose(OverlayKind::Commands, format!("{FORGET}0"));
    assert!(a.config.snapshots.is_empty());
}

#[test]
fn closed_tabs_survive_a_restart_only_when_remembered() {
    let mut config = Config::default();
    config.terminal.remember_closed_tabs = true;
    let mut a = app(config.clone());
    a.open_default_tab();
    a.open_tab(Profile::new("local:b", "B", "b.exe", &[]));
    a.run(Action::CloseTab);
    let state = a.snapshot();
    assert_eq!(state.closed.len(), 1);
    let mut b = app(config);
    b.restore(&state);
    assert_eq!(b.closed_tabs.len(), 1);
    let mut c = app(Config::default());
    c.restore(&state);
    assert!(c.closed_tabs.is_empty());
    let mut d = app(Config::default());
    d.open_default_tab();
    d.open_tab(Profile::new("local:b", "B", "b.exe", &[]));
    d.run(Action::CloseTab);
    assert!(d.snapshot().closed.is_empty());
}

#[test]
fn a_custom_new_tab_menu_lists_chosen_profiles_and_groups() {
    let mut config = Config::parse("[picker]\nnew-tab-menu = [\"local:b\", \"group:Servers\", \"missing\"]\n").unwrap();
    let mut server = Profile::new("custom:s", "Server", "s.exe", &[]);
    server.builtin = false;
    server.group = Some("Servers".into());
    config.profiles.push(server);
    let mut a = app(config);
    a.open_default_tab();
    a.open_overlay(OverlayKind::TabProfiles);
    let values: Vec<_> = a.overlay.as_ref().unwrap().items.iter().map(|p| p.value.clone()).collect();
    assert_eq!(values, ["local:b", "custom:s", crate::picker::MORE_PROFILES]);
    a.choose(OverlayKind::TabProfiles, crate::picker::MORE_PROFILES.into());
    assert_eq!(a.overlay.as_ref().map(|o| o.kind), Some(OverlayKind::Profiles));
}

#[test]
fn all_windows_require_a_trimmed_name_and_at_least_one_saved_tab() {
    let mut a = app(Config::default());
    a.choose(OverlayKind::AllWindowsSnapshotName, "   ".into());
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::SaveAllWindowsSnapshot(_))));
    a.choose(OverlayKind::AllWindowsSnapshotName, "  Work  ".into());
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::SaveAllWindowsSnapshot(name) if name == "Work")));
    let (config, snapshot) = a.build_window_snapshot("Work", Some(vec![]));
    a.store_snapshot(config, snapshot);
    assert!(a.config.snapshots.is_empty());
}


#[test]
fn all_window_capture_uses_each_windows_active_workspace() {
    let mut first = app(Config::default());
    let mut other = app(Config::default());
    for window in [&mut first, &mut other] {
        window.open_default_tab();
        window.tabs[0].title = Some("inactive".into());
        window.submit_workspace_name(false, "Tools");
        window.open_default_tab();
        window.tabs[0].title = Some("active".into());
    }
    let (_, snapshot) = first.build_window_snapshot("Both", Some(vec![&other]));
    assert_eq!(snapshot.windows.len(), 2);
    for window in snapshot.windows {
        assert_eq!(window.tabs.len(), 1);
        assert_eq!(window.tabs[0].title.as_deref(), Some("active"));
    }
}

#[test]
fn all_windows_snapshot_omits_windows_with_only_private_or_held_tabs() {
    let mut skipped = app(Config::default());
    skipped.open_tab(Profile { private: true, ..Default::default() });
    skipped.open_tab(Profile { hold: true, ..Default::default() });
    let mut saved = app(Config::default());
    saved.open_default_tab();
    for (first, other) in [(&skipped,&saved),(&saved,&skipped)] {
        let (_,snapshot) = first.build_window_snapshot("Public",Some(vec![other]));
        assert_eq!(snapshot.windows.len(),1);
        assert_eq!(snapshot.windows[0].tabs.len(),1);
    }
}

#[test]
fn similar_snapshot_names_keep_independent_hidden_profiles() {
    let mut a = app(Config::default());
    a.open_tab(Profile::new("temporary", "first", "first", &[]));
    a.save_snapshot("a b");
    let first = a.config.profiles.iter().find(|p| p.hidden).unwrap().id.clone();
    a.close_tab(0);
    a.open_tab(Profile::new("other", "second", "second", &[]));
    a.save_snapshot("a-b");
    assert!(a.config.profiles.iter().any(|p| p.id == first && p.name == "first"));
    a.forget_snapshot(1);
    assert!(a.config.profiles.iter().any(|p| p.id == first));
    a.save_snapshot("A B");
    assert_eq!(a.config.profiles.iter().filter(|p| p.hidden).count(), 1);
    assert!(a.config.profiles.iter().any(|p| p.hidden && p.name == "second"));
}

#[test]
fn legacy_snapshot_profile_lives_until_the_last_reference_is_removed() {
    let mut a = app(Config::default());
    let id = "snapshot:a-b/tab-0/pane-1";
    a.config.profiles.push(Profile { id: id.into(), hidden: true, ..Default::default() });
    for name in ["a b", "a-b"] {
        let layout = ProfileLayout::Pane { profile: id.into(), cwd: None, options: Default::default() };
        a.config.snapshots.push(WindowSnapshot { name: name.into(), tabs: vec![SnapshotTab { title: None, layout }], windows: Vec::new() });
    }
    a.forget_snapshot(0);
    assert!(a.config.profiles.iter().any(|p| p.id == id));
    a.forget_snapshot(0);
    assert!(!a.config.profiles.iter().any(|p| p.id == id));
}

#[test]
fn snapshot_missing_first_profile_keeps_windows_and_titles() {
    let tab = |id: &str, title: &str| SnapshotTab {
        title: Some(title.into()),
        layout: ProfileLayout::Pane { profile: id.into(), cwd: None, options: Default::default() },
    };
    let missing = tab("deleted", "lost");
    let mut existing = app(Config::default());
    existing.open_default_tab();
    existing.tabs[0].title = Some("original".into());
    existing.open_snapshot_tabs("Saved", vec![missing.clone()]);
    assert_eq!(existing.tabs.len(), 1);
    assert_eq!(existing.tabs[0].title.as_deref(), Some("original"));

    let mut empty = app(Config::default());
    empty.open_snapshot_tabs("Saved", vec![missing.clone()]);
    assert_eq!(empty.tabs.len(), 1);
    assert_eq!(empty.tabs[0].title, None);
    assert_eq!(empty.pane_profile_id(empty.tabs[0].focus), Some("local:a"));

    let mut partial = app(Config::default());
    partial.open_snapshot_tabs("Saved", vec![missing, tab("local:b", "kept")]);
    assert_eq!(partial.tabs.len(), 1);
    assert_eq!(partial.tabs[0].title.as_deref(), Some("kept"));
    assert_eq!(partial.pane_profile_id(partial.tabs[0].focus), Some("local:b"));
}

#[test]
fn stale_snapshot_pick_never_forgets_its_successor() {
    for prefix in [OPEN, FORGET] {
        for case in 0..3 {
            let mut a = app(Config::default());
            a.open_tab(Profile::new("temporary", "Temporary", "test", &[]));
            for name in ["A", "B", "C"] { a.save_snapshot(name); }
            if case == 2 { a.config.snapshots[2].name = "b".into(); }
            a.open_overlay(OverlayKind::Commands);
            let mut config = a.config.clone();
            if case == 0 { config.snapshots.remove(0); }
            if case == 1 { config.snapshots[1].tabs[0].title = Some("new".into()); }
            a.set_config(config.clone());
            a.take_effects();
            a.choose(OverlayKind::Commands, format!("{prefix}1"));
            assert_eq!(a.tabs.len(), 1);
            assert_eq!(a.config.snapshots, config.snapshots);
            assert_eq!(a.config.profiles, config.profiles);
            assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::SaveConfig(_))));
        }
    }
}
