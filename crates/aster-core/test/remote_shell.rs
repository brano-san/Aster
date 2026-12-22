use super::*;
use crate::config::Config;
use crate::profile::Profile;
use std::sync::Arc;

#[test]
fn applying_the_preview_targets_the_original_connection_and_escape_cancels() {
    let mut profile = Profile::new("ssh:box", "Box", "ssh", &[]);
    profile.ssh = Some("me@box".into());
    let mut app = App::new(Config::default(), vec![profile.clone()], true, None, Arc::new(|| {}));
    app.open_tab(profile);
    let pane = app.focused_pane().unwrap();
    app.take_effects();
    for confirm in [false, true] {
        app.remote_shell_report(pane, Report::Preview { token: 17, file: "~/.bashrc".into(), removed: String::new(), added: "shell function\n".into() });
        assert_ne!(app.focused_pane(), Some(pane));
        let mods = Mods { ctrl: true, ..Mods::NONE };
        assert!(!app.hook_preview_key(Key::Enter, Mods::NONE));
        assert!(app.hook_preview_key(if confirm { Key::Enter } else { Key::Escape }, mods));
        assert_eq!(app.focused_pane(), Some(pane));
        assert_eq!(app.take_effects().iter().any(|e| matches!(e, Effect::RemoteShell { pane: p, command: Command::Apply(17) } if *p == pane)), confirm);
    }
}

#[test]
fn a_command_for_a_missing_connection_is_reported_without_its_pane() {
    let mut app = App::new(Config::default(), vec![], true, None, Arc::new(|| {}));
    app.remote_shell_unavailable();
    assert_eq!(app.tab_toast.as_ref().unwrap().text, "Remote shell: the connection is closed");
}
