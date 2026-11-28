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
    assert!(b.choose_snapshot(&format!("{OPEN}0")));
    assert_eq!(b.tabs.len(), 2);
    assert_eq!(b.tabs[0].root.panes().len(), 2);
    assert_eq!(b.tabs[1].title.as_deref(), Some("logs"));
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
    assert!(a.choose_snapshot(&format!("{FORGET}0")));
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
