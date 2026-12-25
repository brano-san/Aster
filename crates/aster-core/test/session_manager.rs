use super::*;
use crate::config::Config;
use crate::keymap::Action;
use crate::profile::Profile;
use std::sync::Arc;

#[test]
fn session_manager_preserves_detached_ids_and_requires_explicit_kill_confirmation() {
    let mut a = App::new(Config::default(), vec![Profile::new("one", "Shell", "shell", &[]), Profile::new("two", "Renamed", "other", &[])], true, None, Arc::new(|| {}));
    a.open_default_tab();
    a.run(Action::SessionManager);
    let req = a.take_effects().into_iter().find_map(|e| match e { Effect::ManagedSessions { request, kill: None } => Some(request), _ => None }).unwrap();
    a.managed_sessions(req, Ok(vec![Detached { id: 64, profile_id: Some("two".into()), title: "Shell".into(), cwd: "folder".into() }]));
    a.choose(OverlayKind::Sessions, "h:64".into());
    a.choose(OverlayKind::SessionActions, "kill".into());
    assert_eq!(a.overlay.as_ref().unwrap().kind, OverlayKind::KillSession);
    assert_eq!(a.overlay.as_ref().unwrap().selected_value().as_deref(), Some("cancel"));
    a.close_overlay();
    assert!(a.take_effects().is_empty());
    a.choose(OverlayKind::Sessions, "h:64".into());
    a.choose(OverlayKind::SessionActions, "resume".into());
    let pane = a.focused_pane().unwrap();
    assert_eq!(a.pane_profile_id(pane), Some("two"));
    assert_eq!(a.take_managed_resume(pane), Some(64));
    assert_eq!(a.take_managed_resume(pane), None);
    assert_eq!(a.panes[&pane].pending.as_ref().unwrap().cwd.as_deref(), Some("folder"));
}

#[test]
fn move_before_spawn_resumes_selected_shell() {
    let make = || App::new(Config::default(), vec![Profile::new("one", "Shell", "shell", &[])], true, None, Arc::new(|| {}));
    let (mut a, mut b) = (make(), make());
    a.open_default_tab();
    b.open_default_tab();
    a.manager.selected = Some(Target::Shell(Detached { id: 64, profile_id: Some("one".into()), title: "Shell".into(), cwd: "folder".into() }));
    a.managed_session_action("resume");
    let pane = a.focused_pane().unwrap();
    assert!(a.move_live_pane(pane, &mut b));
    assert!(!a.has_managed_resume());
    assert!(b.has_managed_resume());
    assert_eq!(a.take_managed_resume(pane), None);
    b.set_viewport(800, 600, 1.0);
    b.frame(&mut aster_gfx::text::Gfx::new(crate::support::Mono, 1024), false);
    assert_eq!(b.take_managed_resume(pane), Some(64));
    assert!(!b.has_managed_resume());
    assert!(b.move_live_pane(pane, &mut a));
    assert_eq!(a.take_managed_resume(pane), None);
}

#[cfg(windows)]
#[test]
fn resuming_a_detached_shell_never_asks_for_administrator_rights() {
    let mut profile = Profile::new("one", "Shell", "shell", &[]);
    profile.admin = Some(true);
    let mut a = App::new(Config::default(), vec![profile], true, None, Arc::new(|| {}));
    a.open_default_tab();
    for (action, elevated) in [("resume", false), ("new", true)] {
        a.manager.selected = Some(Target::Shell(Detached { id: 64, profile_id: Some("one".into()), title: "Shell".into(), cwd: "folder".into() }));
        a.managed_session_action(action);
        let pane = a.focused_pane().unwrap();
        assert_eq!(a.panes[&pane].pending.as_ref().unwrap().elevated, elevated, "{action}");
        assert_eq!(a.panes[&pane].profile.elevated, elevated, "{action}");
    }
}
