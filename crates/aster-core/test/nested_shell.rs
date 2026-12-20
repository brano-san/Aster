use super::*;

#[test]
fn interactive_commands_resolve_host_without_user_or_options() {
    for (command, host) in [
        ("ssh -p 2222 user@Host","host"), ("wsl.exe -d Work","work"), ("wsl","wsl"),
        ("docker exec -it service sh","service"), ("podman exec -i -t service bash","service"),
        ("kubectl exec -n work -it pod -- sh","pod"), ("poetry shell","local"), ("pipenv shell","local"),
        ("nix-shell","local"), ("su -","local"), ("sudo -i","local"), ("sudo -s","local")
    ] { assert_eq!(destination(command,"local").unwrap().0, host); }
    for command in ["docker exec service sh","kubectl get pods","sudo install","echo ssh host","poetry run","ssh"] {
        assert!(destination(command,"local").is_none());
    }
}

fn started() -> (App, PaneId, Instant) {
    let profile = crate::profile::Profile::new("local", "Local", "shell", &[]);
    let mut app = App::new(Default::default(), vec![profile], true, None, std::sync::Arc::new(|| {}));
    app.open_default_tab();
    let id = app.focused_pane().unwrap();
    app.panes.get_mut(&id).unwrap().pending = None;
    app.panes[&id].terminal.lock().feed(b"\x1b]133;A\x07$ \x1b]133;B\x07ssh user@host\r\n\x1b]133;C\x07");
    app.woken();
    let due = app.panes[&id].status.nested.as_ref().unwrap().due.unwrap();
    (app, id, due)
}

#[test]
fn three_seconds_and_output_are_required_and_a_new_prompt_cancels() {
    let (mut app, id, due) = started();
    let terminal = app.panes[&id].terminal.clone();
    app.update_pane_status(due);
    assert!(!app.panes[&id].status.nested.as_ref().unwrap().ready);
    terminal.lock().feed(b"connected\r\n");
    app.update_pane_status(due);
    assert!(app.panes[&id].status.nested.as_ref().unwrap().ready);
    terminal.lock().feed(b"\x1b]133;A\x07");
    app.update_pane_status(due);
    assert!(app.panes[&id].status.nested.is_none());
}

#[test]
fn exclusion_is_persisted_for_only_the_selected_host() {
    let (mut app, id, due) = started();
    app.panes[&id].terminal.lock().feed(b"connected\r\n");
    app.update_pane_status(due - Duration::from_millis(1));
    assert!(!app.panes[&id].status.nested.as_ref().unwrap().ready);
    app.update_pane_status(due);
    app.choose_nested(id, true);
    let config = config::Config::parse(&app.config.to_text()).unwrap();
    assert!(!allowed(&config.terminal, "HOST"));
    assert!(allowed(&config.terminal, "other"));
    assert!(app.take_effects().iter().any(|e| matches!(e, crate::app::Effect::SaveConfig(_))));
}

#[test]
fn enable_inserts_a_single_unsubmitted_line_and_rechecks_private_input() {
    let (mut app, id, due) = started();
    let terminal = app.panes[&id].terminal.clone();
    terminal.lock().feed(b"Password: ");
    app.update_pane_status(due);
    let grid = Rect::new(0.0, 0.0, 300.0, 320.0);
    assert!(app.nested_chip(id, grid, 16.0, 1.0).is_none());
    terminal.lock().feed(b"\r\nuser@host $ ");
    let [first, second] = app.nested_chip(id, grid, 16.0, 1.0).unwrap();
    assert!(second.y > first.bottom());
    app.take_effects();
    app.choose_nested(id, false);
    let bytes = app.take_effects().into_iter().find_map(|e| match e {
        crate::app::Effect::Write { pane, bytes, .. } if pane == id => Some(bytes),
        _ => None,
    }).unwrap();
    assert!(!bytes.contains(&b'\r') && !bytes.contains(&b'\n'));
    assert!(String::from_utf8(bytes).unwrap().contains("133;A"));
}
