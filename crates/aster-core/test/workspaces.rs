use super::*;
use crate::config::Config;
use crate::input::Key;
use crate::profile::Profile;
use std::sync::Arc;

fn app() -> App {
    App::new(Config::default(), vec![Profile::new("shell", "Shell", "shell", &[])], true, None, Arc::new(|| {}))
}

#[test]
fn workspace_ranking_uses_root_components_then_recent_visits() {
    let mut a = app();
    a.submit_workspace_name(false, "Tools");
    a.workspace_info.root = Some("/project".into());
    a.submit_workspace_name(false, "Build");
    a.workspace_info.root = Some("/project/build".into());
    a.submit_workspace_name(false, "Other");
    a.open_default_tab();
    a.focused_terminal().unwrap().lock().set_cwd(Some("/project/build/src".into()));
    let labels = |a: &App| a.workspace_picks().into_iter().map(|p| p.label).collect::<Vec<_>>();
    assert_eq!(&labels(&a)[..3], ["Build", "Tools", "Other"]);
    a.focused_terminal().unwrap().lock().set_cwd(Some("/project-copy".into()));
    assert_eq!(&labels(&a)[..3], ["Other", "Build", "Tools"]);
    let state = a.snapshot();
    let mut restored = app();
    restored.restore(&state);
    assert_eq!(restored.workspace_info, a.workspace_info);
    assert_eq!(restored.workspaces[0].info, a.workspaces[0].info);
}

#[test]
fn sidebar_edits_the_other_workspace_and_restores_its_pin_note_and_default_profile() {
    use crate::{keymap::Action, workspace_panel::Id};
    let mut a = app();
    let extra = Profile::new("other", "Other shell", "other", &[]);
    a.profiles.push(extra.clone());
    a.open_default_tab();
    let first = a.focused_pane().unwrap();
    a.submit_workspace_name(false, "Tools");
    let id = Id(None);
    a.workspace_action(id.clone(), Action::PinWorkspace);
    a.workspace_action(id.clone(), Action::WorkspaceProfile);
    a.choose(OverlayKind::WorkspaceProfile, extra.id.clone());
    a.workspace_action(id.clone(), Action::WorkspaceColor);
    a.choose(OverlayKind::WorkspaceColor, "#57AB5A".into());
    a.workspace_info_mut(&id).unwrap().note = "First line\nSecond line".into();
    assert_eq!(a.workspace.as_deref(), Some("Tools"));
    assert!(a.workspace_rows(0..1)[0].pinned);
    assert_eq!(a.workspace_rows(0..1)[0].color, Some(0x57ab5a));
    assert!(a.workspace_picks().iter().any(|r| r.note == "First line"));
    let state = a.snapshot();
    let mut b = app();
    b.profiles.push(extra.clone());
    b.restore(&state);
    assert!(b.workspaces.iter().any(|w| w.info.pinned && w.info.note.ends_with("Second line")));
    assert!(a.activate_workspace_for_pane(first));
    a.open_default_tab();
    assert_eq!(a.panes[&a.focused_pane().unwrap()].source_profile.id, extra.id);
}

#[test]
fn workspace_suggestion_requires_a_new_git_root_and_keeps_its_live_tab() {
    let mut a = app();
    a.submit_workspace_name(false, "Tools");
    a.open_default_tab();
    a.workspace_info.root = Some("/other".into());
    let pane = a.focused_pane().unwrap();
    let root = "/projects/workspace-offer-fixture";
    a.workspace_root_resolved(pane, "/projects/workspace-offer-fixture/src", root);
    assert!(a.workspace_offers.is_empty());
    a.workspace_root_resolved(pane, root, root);
    a.toast("Other notice".into(), TOAST);
    let offer = a.workspace_offers.front_mut().unwrap();
    assert!(offer.until.is_none());
    offer.button = aster_gfx::render::Rect::new(0.0, 0.0, 20.0, 20.0);
    assert!(a.accept_workspace_offer(5.0, 5.0));
    assert_eq!(a.workspace.as_deref(), Some("workspace-offer-fixture"));
    assert_eq!(a.workspace_info.root.as_deref(), Some(root));
    assert_eq!(a.focused_pane(), Some(pane));
    a.workspace_root_resolved(pane, root, root);
    assert!(a.workspace_offers.is_empty());
}

#[test]
fn workspace_color_maximizes_minimum_distance_to_used_hues() {
    let used = [0xff0000, 0x0080ff];
    let chosen = workspace_color(&used);
    let distance = |color| used.iter().map(|other| {
        let diff = (hue(color) - hue(*other)).abs();
        diff.min(360.0 - diff)
    }).fold(360.0, f32::min);
    for candidate in crate::app::TAB_COLORS.iter().skip(1) {
        let color = u32::from_str_radix(&candidate.1[1..], 16).unwrap();
        assert!(distance(chosen) >= distance(color));
    }
}

#[test]
fn workspace_deletion_refuses_active_and_closes_sessions_only_after_confirmation() {
    let mut a = app();
    a.open_default_tab();
    let original = a.focused_pane().unwrap();
    a.submit_workspace_name(false, "Other");
    a.request_workspace_delete("");
    assert!(a.close_confirm.is_none());
    assert!(a.tab_toast.is_some());
    a.request_workspace_delete("0");
    a.close_key(Key::Escape);
    assert!(a.panes.contains_key(&original));
    a.request_workspace_delete("0");
    a.close_key(Key::Left);
    a.close_key(Key::Enter);
    assert!(!a.panes.contains_key(&original));
    assert!(a.workspaces.is_empty());
}

#[test]
fn first_workspace_folder_uses_the_process_without_an_osc_cwd() {
    let mut a = app();
    a.open_default_tab();
    let pane = a.focused_pane().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    a.set_folder_queue(std::sync::Arc::new(move |work| tx.send(work).unwrap()));
    a.set_pane_pid(pane, 42);
    a.poll_new_workspace_folders();
    let work = rx.try_recv().unwrap();
    std::thread::spawn(move || work.run(|_| Some("/work/sub".into()))).join().unwrap();
    a.woken();
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::WorkspaceRoot(id, dir) if *id == pane && dir == "/work/sub")));
    a.workspace_root_resolved(pane, "/work/sub", "/work");
    assert_eq!(a.workspace_info.root.as_deref(), Some("/work"));
}

#[test]
fn first_workspace_folder_waits_while_another_host_reports_its_own() {
    let mut a = app();
    a.set_local_hostname(Some("here".into()));
    a.open_default_tab();
    let pane = a.focused_pane().unwrap();
    let report = |a: &mut App, text: &str| {
        a.terminal(pane).unwrap().lock().feed(format!("\x1b]{text}\x07").as_bytes());
        a.take_effects();
        a.poll_new_workspace_folders();
        a.take_effects().into_iter().filter_map(|e| if let Effect::WorkspaceRoot(_, dir) = e { Some(dir) } else { None }).collect::<Vec<_>>()
    };
    assert!(report(&mut a, "7;file://server/home/x").is_empty());
    assert_eq!(a.workspace_info.root, None);
    assert_eq!(report(&mut a, "7;file://here/work"), ["/work"]);
    assert_eq!(a.workspace_info.root.as_deref(), Some("/work"));
}

#[cfg(windows)]
#[test]
fn first_workspace_folder_on_a_network_share_is_kept_without_examining_it() {
    let mut a = app();
    a.open_default_tab();
    let pane = a.focused_pane().unwrap();
    a.take_effects();
    a.terminal(pane).unwrap().lock().feed(b"\x1b]9;9;\\\\srv\\share\x07");
    a.poll_new_workspace_folders();
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::WorkspaceRoot(..))));
    assert_eq!(a.workspace_info.root.as_deref(), Some(r"\\srv\share"));
}

#[cfg(windows)]
#[test]
fn first_workspace_folder_inside_a_local_linux_system_is_examined() {
    let mut a = app();
    a.open_default_tab();
    let pane = a.focused_pane().unwrap();
    a.take_effects();
    a.terminal(pane).unwrap().lock().feed(b"\x1b]9;9;\\\\wsl.localhost\\Ubuntu\\work\x07");
    a.poll_new_workspace_folders();
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::WorkspaceRoot(_, dir) if dir == r"\\wsl.localhost\Ubuntu\work")));
}

#[test]
fn workspace_offer_records_acceptance_and_expiry_but_survives_other_toasts() {
    let mut a = app();
    a.open_default_tab();
    a.submit_workspace_name(false, "Tools");
    a.open_default_tab();
    let pane = a.focused_pane().unwrap();
    let now = std::time::Instant::now();
    for (root, accept) in [("/projects/r2-expired", false), ("/projects/r2-accepted", true)] {
        a.workspace_root_resolved(pane,root,root);
        let key = a.workspace_offers.front().unwrap().key.clone();
        a.toast("other".into(),TOAST);
        a.expire_workspace_offers(now);
        assert_eq!(a.workspace_offers.front().unwrap().key,key);
        assert!(!OFFERED.lock().unwrap().contains(&key));
        let offer = a.workspace_offers.front_mut().unwrap();
        if accept {
            offer.button = aster_gfx::render::Rect::new(4.0,4.0,30.0,20.0);
            assert!(a.accept_workspace_offer(8.0,8.0));
        } else {
            offer.until = Some(now);
            a.expire_workspace_offers(now);
        }
        assert!(a.workspace_offers.is_empty());
        assert!(OFFERED.lock().unwrap().contains(&key));
    }
}

#[test]
fn workspace_excludes_hidden_choices_and_opens_its_saved_default() {
    let mut a = app();
    let p = Profile::new("local:wsl:Test", "Test", "wsl", &[]);
    a.workspace_info.default_profile = Some(p.id.clone());
    a.profiles.push(p);
    a.config.builtin_profiles.wsl = false;
    assert!(!a.workspace_profile_picks().iter().any(|p| p.value == "local:wsl:Test"));
    a.open_default_tab();
    assert_eq!(a.tab_title(0), "Test");
}

#[test]
fn unavailable_workspace_offer_does_not_consume_the_folder() {
    let mut a = app();
    a.open_default_tab();
    a.submit_workspace_name(false, "Tools");
    a.open_default_tab();
    let pane = a.focused_pane().unwrap();
    let root = "/projects/withdrawn-offer";
    a.workspace_root_resolved(pane, root, root);
    let offer = a.workspace_offers.front_mut().unwrap();
    offer.button = aster_gfx::render::Rect::new(0.0, 0.0, 20.0, 20.0);
    a.switch_workspace(0);
    assert!(!a.accept_workspace_offer(5.0, 5.0));
    assert!(a.workspace_offers.is_empty());
    a.switch_workspace(0);
    a.workspace_root_resolved(pane, root, root);
    assert_eq!(a.workspace_offers.len(), 1);
    a.close_tab(0);
    a.expire_workspace_offers(std::time::Instant::now());
    assert!(a.workspace_offers.is_empty());
}

#[test]
fn workspace_slices_match_full_order_and_include_hidden_descendant_activity() {
    let mut a = app();
    a.open_default_tab();
    let first = a.focused_pane().unwrap();
    a.run(crate::keymap::Action::SplitRight);
    a.submit_workspace_name(false, "Tools");
    a.workspace_info_mut(&crate::workspace_panel::Id(None)).unwrap().pinned = true;
    a.terminal(first).unwrap().lock().feed(b"new");
    let count = a.workspace_row_count();
    let rows = a.workspace_rows(0..count);
    assert_eq!(rows.len(), count);
    assert!(a.workspace_rows(0..1)[0].activity);
    for first in 0..=count {
        let visible = a.workspace_rows(first..first + 2);
        let reference = &rows[first..(first + 2).min(count)];
        assert_eq!(visible.len(), reference.len());
        for (row, expected) in visible.iter().zip(reference) {
            assert_eq!(row.title, expected.title);
            assert_eq!(row.activity, expected.activity);
            assert_eq!(row.needs_input, expected.needs_input);
        }
    }
}

#[test]
fn workspace_header_and_click_reuse_observed_hidden_output() {
    use crate::workspace_panel::PANEL_LOCKS;
    let mut a = app();
    a.set_viewport(1100, 700, 1.0);
    for _ in 0..100 { a.open_default_tab(); }
    let hidden = a.tabs[0].focus;
    a.workspace_panel = Some(0);
    a.chrome = a.tab_chrome();
    a.woken();
    assert_eq!(a.workspace_row_count(), 201);
    PANEL_LOCKS.set(0);
    assert!(!a.workspace_rows(0..1)[0].activity);
    let first = PANEL_LOCKS.replace(0);
    let _ = a.workspace_rows(0..1);
    let stable = PANEL_LOCKS.replace(0);
    let rect = a.sidebar_geometry_at(a.chrome.workspaces).row(0, 0.0);
    assert!(a.workspace_panel_down(rect.x + 2.0, rect.y + 2.0, crate::input::MouseButton::Left));
    let click = PANEL_LOCKS.replace(0);
    a.terminal(hidden).unwrap().lock().feed(b"new");
    a.woken();
    assert!(a.workspace_rows(0..1)[0].activity);
    assert!(a.workspace_rows(2..3)[0].activity);
    let output = PANEL_LOCKS.replace(0);
    a.config.notifications.from_programs = crate::config::ProgramNotifications::Always;
    a.program_notify(hidden, "note".into(), String::new(), String::new(), Default::default(), true);
    assert!(a.workspace_rows(0..1)[0].needs_input);
    a.activate(0);
    a.tab_frame(0);
    assert!(!a.workspace_rows(0..1)[0].activity);
    a.run(crate::keymap::Action::SplitRight);
    assert_eq!(a.workspace_row_count(), 202);
    assert_eq!([first, stable, click, output], [0; 4]);
}

#[test]
fn session_sources_stops_at_hidden_limit() {
    let mut a = app();
    a.open_default_tab();
    let first = a.focused_pane().unwrap();
    for _ in 1..32 { a.open_default_tab(); }
    a.workspaces.push(Workspace { tabs: std::mem::take(&mut a.tabs), ..Workspace::default() });
    SEARCH_LABELS.set(0);
    assert!(a.hidden_workspace_search_panes(0).is_empty());
    let sources = a.hidden_workspace_search_panes(1);
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0].0, first);
    assert_eq!(SEARCH_LABELS.get(), 1);
}
