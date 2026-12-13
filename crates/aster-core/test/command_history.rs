use super::*;
use aster_vt::{CommandTiming, CompletedCommand};

#[test]
fn history_ranking_combines_recency_frequency_context_and_filters() {
    let now = 100 * 86400;
    let row = |text: &str, age, cwd: &str, profile: &str, exit| Entry {
        command: CompletedCommand { text: text.into(), exit: Some(exit), timing: CommandTiming { started: now - age, duration_ms: 10, cwd: Some(cwd.into()) } },
        profile: profile.into(), host: (profile == "Remote").then(|| "build".into()),
    };
    let search = HistorySearch { entries: Arc::new(vec![row("one", 0, "/src", "Local", 0), row("two", 0, "/tmp", "Remote", 1), row("two", 60, "/tmp", "Remote", 1), row("old", 90 * 86400, "/src", "Local", 0)]), cwd: Some("/src".into()), profile: "Local".into(), request: 1 };
    assert_eq!(search.ranked("", now), [0, 1, 3]);
    assert_eq!(search.ranked("host:bui profile:rem cwd:tmp exit:!0 tw", now), [1]);
    assert_eq!(search.ranked("exit:0 old", now), [3]);
}

#[test]
fn shell_marks_only_persist_completed_commands_in_enabled_nonprivate_panes() {
    for (private, enabled, expected) in [(true, true, 0), (false, false, 0), (false, true, 2)] {
        let mut profile = crate::profile::Profile::new("local:test", "Test", "shell", &[]);
        profile.private = private;
        let mut config = crate::config::Config::default();
        config.terminal.command_history = enabled;
        let mut app = App::new(config, vec![profile.clone()], true, None, Arc::new(|| {}));
        app.open_tab(profile);
        let pane = app.focused_pane().unwrap();
        app.terminal(pane).unwrap().lock().feed(b"\x1b]133;B\x07one\r\n\x1b]133;C\x07\x1b]133;D;0\x07\x1b]133;B\x07two\r\n\x1b]133;C\x07\x1b]133;D;1\x07");
        app.woken();
        let entries: Vec<_> = app.take_effects().into_iter().filter_map(|e| if let Effect::AppendHistory(entry) = e { Some(entry) } else { None }).collect();
        assert_eq!(entries.len(), expected);
        if expected != 0 {
            assert_eq!(entries[0].command.text, "one");
            assert_eq!(entries[1].command.text, "two");
            assert_eq!(entries[1].command.exit, Some(1));
        }
    }
}

#[test]
fn history_also_masks_profile_arguments_and_host() {
    let mut config = crate::config::Config::default();
    config.terminal.command_history = true;
    config.privacy.mask_secrets = crate::config::MaskSecrets::CopiesAndExports;
    config.privacy.secret_patterns = vec!["restricted".into()];
    let mut app = App::new(config, Vec::new(), true, None, Arc::new(|| {}));
    app.run_command(&["job".into(), "restricted".into()], None);
    let id = app.focused_pane().unwrap();
    app.panes.get_mut(&id).unwrap().profile.ssh = Some("restricted.local".into());
    app.record_command(id, CompletedCommand { text: "job".into(), exit: None, timing: CommandTiming { started: 0, duration_ms: 0, cwd: None } });
    let row = app.take_effects().into_iter().find_map(|e| if let Effect::AppendHistory(entry) = e { Some(entry) } else { None }).unwrap();
    assert!(!row.profile.contains("restricted"));
    assert!(!row.host.unwrap().contains("restricted"));
}
