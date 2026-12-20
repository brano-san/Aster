use super::*;

#[test]
fn assignments_quote_literals_for_each_supported_shell() {
    assert_eq!(Shell::Posix.literal("APP", "it's $ok").as_deref(), Some("export APP='it'\\''s $ok'"));
    assert_eq!(Shell::Fish.literal("APP", "a\\b'c").as_deref(), Some("set -gx APP 'a\\\\b\\'c'"));
    assert_eq!(Shell::PowerShell.literal("APP", "it's $ok").as_deref(), Some("$env:APP = 'it''s $ok'"));
    assert_eq!(Shell::Cmd.literal("APP", "a & b").as_deref(), Some("set \"APP=a & b\""));
    assert!(Shell::Cmd.literal("APP", "%PATH%").is_none());
    assert!(Shell::Posix.literal("A;cmd", "").is_none());
    assert!(Shell::Posix.literal("VAR", "one\ntwo").is_none());
}

#[test]
fn protected_assignments_read_data_outside_the_command_history() {
    assert_eq!(Shell::Posix.read("TOKEN", "mark").unwrap(), " printf '%s' 'mark'; IFS= read -rs TOKEN && export TOKEN");
    assert_eq!(Shell::Fish.read("TOKEN", "mark").unwrap(), " read -s --prompt-str 'mark' TOKEN; and set -gx TOKEN \"$TOKEN\"");
    assert!(Shell::PowerShell.read("TOKEN","mark").unwrap().contains("Read-Host 'mark' -AsSecureString"));
    assert!(Shell::Cmd.read("TOKEN","mark").is_none());
}

#[test]
fn configuration_validates_all_three_value_sources() {
    let set: Set = toml::from_str("name='Build'\n[vars]\nSTAGE='test'\nTOKEN={vault='label'}\nOTHER={command='read-value'}").unwrap();
    assert!(set.valid());
    assert!(toml::from_str::<Set>("name='Bad'\n[vars]\nVAR={vault='a',command='b'}").is_err());
}

fn target(command: &str, value: Value) -> (App, PaneId) {
    let profile = crate::profile::Profile::new("local", "Local", command, &[]);
    let mut app = App::new(Default::default(), vec![profile], true, None, std::sync::Arc::new(|| {}));
    app.config.env_sets.push(Set { name: "test".into(), vars: [("VAR".into(), value)].into() });
    app.open_default_tab();
    let id = app.focused_pane().unwrap();
    let pane = app.panes.get_mut(&id).unwrap();
    pane.pid = Some(42);
    pane.pending = None;
    (app, id)
}

fn requested(app: &mut App, id: PaneId) -> bool {
    app.pick_env_set();
    app.choose(OverlayKind::EnvSets(id), "0".into());
    app.take_effects().iter().any(|e| matches!(e, Effect::ApplyEnvSet { pane, .. } if *pane == id))
}

#[test]
fn literal_sets_require_an_idle_prompt() {
    let (mut app, id) = target("sh", Value::Literal("one".into()));
    let vt = app.panes[&id].terminal.clone();
    assert!(!requested(&mut app, id));
    vt.lock().feed(b"\x1b]133;A\x07");
    assert!(requested(&mut app, id));
    vt.lock().feed(b"\x1b]133;B\x07run\r\n\x1b]133;C\x07");
    assert!(!requested(&mut app, id));
    vt.lock().feed(b"\x1b]133;D;0\x07");
    assert!(!requested(&mut app, id));
    vt.lock().feed(b"\x1b]133;B\x07");
    assert!(requested(&mut app, id));
}

#[test]
fn fetching_values_keeps_the_original_pane_and_generation() {
    let (mut app, id) = target("sh", Value::Command { command: "value".into() });
    app.panes[&id].terminal.lock().feed(b"\x1b]133;A\x07");
    let generation = app.panes[&id].generation;
    assert!(requested(&mut app, id));
    app.open_default_tab();
    assert_ne!(app.focused_pane(), Some(id));
    assert!(app.env_target(id, generation));
    assert!(!app.env_target(id, generation + 1));
}

#[test]
fn vault_requires_a_silent_reader() {
    let (mut app, id) = target("cmd.exe", Value::Vault { vault: "key".into() });
    app.panes[&id].terminal.lock().feed(b"\x1b]133;A\x07");
    assert!(!requested(&mut app, id));
    assert!(Shell::Posix.read("VAR", "marker").unwrap().contains("read -rs "));
    assert!(Shell::Fish.read("VAR", "marker").unwrap().contains("read -s "));
}

#[test]
fn env_picker_rejects_reorder_and_restarted_pane() {
    for case in 0..4 {
        let (mut a, pane) = target("sh", Value::Literal("one".into()));
        a.panes[&pane].terminal.lock().feed(b"\x1b]133;A\x07");
        a.config.env_sets.push(Set { name: "test".into(), vars: [("VAR".into(), Value::Literal("two".into()))].into() });
        a.pick_env_set();
        let mut config = a.config.clone();
        match case {
            0 => config.env_sets.reverse(),
            1 => config.env_sets[0] = config.env_sets[1].clone(),
            2 => a.panes.get_mut(&pane).unwrap().generation += 1,
            _ => config.terminal.font_size += 1.0,
        }
        a.set_config(config);
        if case < 2 { assert!(a.overlay.is_none()); }
        if a.overlay.is_some() { a.choose(OverlayKind::EnvSets(pane), "0".into()); }
        let effects = a.take_effects();
        assert_eq!(effects.iter().filter(|e| matches!(e, Effect::ApplyEnvSet { .. })).count(), usize::from(case == 3));
    }
}
