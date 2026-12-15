use super::*;
use crate::config::Config;
use crate::input::{Event, Key, Mods};
use crate::keymap::Action;
use crate::profile::Profile;
use std::sync::Arc;

fn app(count: usize) -> App {
    let mut config = Config::parse("[[groups]]\nid='team'\nname='Team'\n[[groups]]\nid='qa'\nname='QA'\nparent='team'").unwrap();
    for i in 0..=count {
        let mut p = Profile::new(&format!("p{i}"), &format!("Node {i}"), "shell", &[]);
        p.group = Some(if i == 0 { "Team" } else { "QA" }.into());
        p.builtin = false;
        p.hidden = i == count;
        config.profiles.push(p);
    }
    App::new(config, Vec::new(), true, None, Arc::new(|| {}))
}

fn enter(a: &mut App) {
    a.on_event(Event::Key { key: Key::Enter, mods: Mods::NONE, pressed: true });
}

#[test]
fn group_launch_confirms_four_visible_profiles_and_allows_cancellation() {
    let mut a = app(4);
    let initial = a.tabs.len();
    let action = Action::from_id("open-group.team").unwrap();
    assert_eq!(action.id(), "open-group.team");
    a.run(action.clone());
    assert_eq!(a.overlay.as_ref().unwrap().kind, OverlayKind::OpenGroup);
    assert_eq!(a.overlay.as_ref().unwrap().group_members.len(), 4);
    enter(&mut a);
    assert_eq!(a.tabs.len(), initial);
    a.run(action);
    a.overlay.as_mut().unwrap().select(1);
    enter(&mut a);
    assert_eq!(a.tabs.len(), initial + 4);
    assert_eq!(a.background_launches.len(), 4);
}

#[test]
fn group_launch_continues_and_reports_all_failures_together() {
    let mut a = app(3);
    a.request_profile_group("team");
    assert!(a.overlay.is_none());
    let panes = a.background_launches.clone();
    assert_eq!(panes.len(), 3);
    a.spawn_failed(panes[0], "error");
    a.set_pane_pid(panes[1], 42);
    assert!(a.tab_toast.is_none());
    a.spawn_failed(panes[2], "error");
    assert!(a.group_launches.is_empty());
    assert!(a.tab_toast.as_ref().unwrap().text.contains("Node 0, Node 2"));
}

#[test]
fn picker_and_sidebar_open_the_same_group() {
    let mut a = app(4);
    a.run(Action::ProfileSelector);
    let overlay = a.overlay.as_mut().unwrap();
    let i = overlay.shown.iter().position(|(i, _)| overlay.items[*i].value == format!("{OPEN}qa")).unwrap();
    overlay.select(i);
    enter(&mut a);
    assert_eq!(a.background_launches.len(), 3);
    a.open_sidebar_group_menu("team".into(), 5.0, 5.0);
    a.menu_key(Key::Down);
    a.menu_key(Key::Enter);
    assert_eq!(a.overlay.as_ref().unwrap().group_members.len(), 4);
}

#[test]
fn moved_group_launch_reports_one_failure_to_its_original_batch() {
    let mut source = app(2);
    let mut dest = app(0);
    source.request_profile_group("team");
    let panes = source.background_launches.clone();
    assert!(source.move_live_pane(panes[0], &mut dest));
    source.set_pane_pid(panes[1], 42);
    assert_eq!(source.group_launches.len(), 1);
    dest.spawn_failed(panes[0], "error");
    dest.group_result(panes[0], true);
    source.woken();
    assert!(source.group_launches.is_empty());
    assert_eq!(source.tab_toast.as_ref().unwrap().text, "Failed to open profiles: Node 0");
    source.tab_toast = None;
    source.group_result(panes[0], false);
    source.woken();
    assert!(source.tab_toast.is_none());
}

#[test]
fn moved_group_launch_survives_round_trip_and_finishes_on_close() {
    let mut source = app(2);
    let mut dest = app(0);
    source.request_profile_group("team");
    let panes = source.background_launches.clone();
    assert!(source.move_live_pane(panes[0], &mut dest));
    assert!(dest.move_live_pane(panes[0], &mut source));
    source.set_pane_pid(panes[0], 42);
    assert!(source.move_live_pane(panes[1], &mut dest));
    dest.close_pane(panes[1]);
    source.woken();
    assert!(source.group_launches.is_empty());
    assert!(source.tab_toast.is_none());
}

#[test]
fn moved_group_disconnect_settles_before_reconnect() {
    for restart in [false, true] {
        let mut source = app(2);
        let mut dest = app(0);
        source.request_profile_group("team");
        let ids = source.background_launches.clone();
        let pane = source.panes.get_mut(&ids[0]).unwrap();
        pane.profile.ssh = Some("box".into());
        pane.ssh_connecting = true;
        pane.retry_launch = pane.pending.take().map(Box::new);
        assert!(source.move_live_pane(ids[0], &mut dest));
        source.spawn_failed(ids[1], "failed");
        dest.run(if restart { Action::ReconnectTab } else { Action::DisconnectTab });
        assert_eq!(dest.panes[&ids[0]].generation, 1);
        source.woken();
        assert!(source.group_launches.is_empty());
        assert_eq!(source.tab_toast.take().unwrap().text, "Failed to open profiles: Node 1");
        if !restart { dest.run(Action::ReconnectTab); }
        dest.group_result(ids[0], true);
        source.woken();
        assert!(source.tab_toast.is_none());
    }
}
