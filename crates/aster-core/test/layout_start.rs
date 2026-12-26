use super::*;

#[test]
fn substitutions_reach_split_children_and_preserve_literal_braces() {
    let mut layout: ProfileLayout = toml::from_str(r#"
kind="split"
vertical=true
ratio=0.5
[params]
project="one"
[a]
kind="pane"
profile="a"
cwd="{worktree}/{project}"
title="Editing {project}"
commands=["build {project}", "echo {unknown}"]
[b]
kind="pane"
profile="b"
focus=true
"#).unwrap();
    let values = [("worktree".into(), "/project".into()), ("project".into(), "{two}".into())].into_iter().collect();
    layout.substitute(&values, &[]);
    assert!(layout.options().params.is_empty());
    let ProfileLayout::Split { a, b, .. } = layout else { panic!() };
    assert!(b.options().focus);
    let ProfileLayout::Pane { cwd, options, .. } = *a else { panic!() };
    assert_eq!(cwd.as_deref(), Some("/project/{two}"));
    assert_eq!(options.title.as_deref(), Some("Editing {two}"));
    assert_eq!(options.commands, ["build '{two}'", "echo {unknown}"]);
}

#[test]
fn worktree_uses_sibling_directory_and_separate_arguments() {
    let repo = std::path::Path::new("projects").join("local repo");
    let (path, args) = worktree_args(&repo, "topic/docs").unwrap();
    assert_eq!(path, repo.with_file_name("local repo-topic-docs"));
    assert_eq!(args, ["worktree", "add", "-b", "topic/docs", "--", path.to_str().unwrap()]);
    for branch in ["-other", "../outside", "a//b", "a.lock", "a;tool", "a b"] { assert!(worktree_args(&repo, branch).is_none()); }
}

#[test]
fn commands_quote_values_by_default_but_leave_explicit_raw_values_alone() {
    let mut layout: ProfileLayout = toml::from_str(r#"
kind = "pane"
profile = "unix"
commands = ["build {value}", "build {value:raw}", "build --dir={value}"]
"#).unwrap();
    let values = [("value".into(), "one two; extra".into())].into_iter().collect();
    layout.substitute(&values, &[]);
    assert_eq!(layout.options().commands, ["build 'one two; extra'", "build one two; extra", "build --dir='one two; extra'"]);
}

#[test]
fn layout_waits_for_integration_and_retries_after_private_input() {
    for integrated in [true, false] {
        let mut profile = Profile::new("local", "Local", "shell", &[]);
        profile.shell_integration = Some(integrated);
        let mut app = App::new(Default::default(), vec![profile], true, None, std::sync::Arc::new(|| {}));
        app.open_default_tab();
        let id = app.focused_pane().unwrap();
        let pane = app.panes.get_mut(&id).unwrap();
        pane.pid = Some(42);
        pane.pending = None;
        pane.layout_commands.push("build".into());
        let term = pane.terminal.clone();
        let now = app.clock();
        app.start_layout_commands(now);
        let due = now + Duration::from_secs(if integrated { 10 } else { 1 });
        assert_eq!(app.panes[&id].layout_due, Some(due));
        term.lock().feed(b"Password: ");
        app.start_layout_commands(due);
        assert_eq!(app.panes[&id].layout_commands, ["build"]);
        term.lock().feed(b"\r\n\x1b]133;A\x07$ ");
        app.start_layout_commands(due + Duration::from_secs(1));
        assert!(app.panes[&id].layout_commands.is_empty());
    }
}

fn scripted_layout_pane() -> (App, PaneId, std::sync::Arc<std::sync::atomic::AtomicBool>) {
    use crate::profile::{LoginStep, Stream};
    let step = |expect: &str| LoginStep { expect: expect.into(), send: "x".into(), ..Default::default() };
    let stream = Stream { login: Some(vec![step("login:"), step("password:")]), ..Default::default() };
    let profile = Profile { socket: Some("telnet://host:23".into()), stream: Some(stream), ..Profile::new("device", "Device", "", &[]) };
    let mut app = App::new(Default::default(), vec![profile], true, None, std::sync::Arc::new(|| {}));
    app.open_default_tab();
    let id = app.focused_pane().unwrap();
    let login = app.await_login(id).unwrap();
    let pane = app.panes.get_mut(&id).unwrap();
    pane.pending = None;
    pane.layout_commands.push("build".into());
    app.take_effects();
    (app, id, login)
}

fn typed(app: &mut App) -> String {
    app.take_effects().into_iter().filter_map(|effect| if let Effect::Write { bytes, .. } = effect { Some(String::from_utf8(bytes).unwrap()) } else { None }).collect()
}

#[test]
fn layout_commands_wait_for_the_end_of_the_login_script() {
    let (mut app, id, login) = scripted_layout_pane();
    let now = app.clock();
    for seconds in [0, 1, 2] { app.start_layout_commands(now + Duration::from_secs(seconds)); }
    assert_eq!(typed(&mut app), "");
    assert_eq!(app.panes[&id].layout_commands, ["build"]);
    login.store(true, std::sync::atomic::Ordering::Release);
    app.start_layout_commands(now + Duration::from_secs(3));
    assert_eq!(typed(&mut app), "");
    app.start_layout_commands(now + Duration::from_secs(4));
    assert_eq!(typed(&mut app), "build\r");
}

#[test]
fn layout_commands_wait_for_a_prompt_newer_than_the_login_script() {
    for newer in [true, false] {
        let (mut app, id, login) = scripted_layout_pane();
        let now = app.clock();
        let at = |millis| now + Duration::from_millis(millis);
        let feed = |app: &App, bytes: &[u8]| app.terminal(id).unwrap().lock().feed(bytes);
        feed(&app, b"\x1b]133;A\x07$ ssh inner\r\n");
        app.start_layout_commands(now);
        login.store(true, std::sync::atomic::Ordering::Release);
        for millis in [29_900, 30_100] { app.start_layout_commands(at(millis)); }
        assert_eq!(typed(&mut app), "");
        feed(&app, b"ann@inner's password: ");
        app.start_layout_commands(at(30_900));
        assert_eq!(typed(&mut app), "");
        feed(&app, if newer { b"\r\n\x1b]133;A\x07$ " } else { b"\r\n$ " });
        app.start_layout_commands(at(30_901));
        assert_eq!(typed(&mut app), if newer { "build\r" } else { "" });
        app.start_layout_commands(at(31_150));
        assert_eq!(typed(&mut app), if newer { "" } else { "build\r" });
    }
}

#[test]
fn layout_commands_are_sent_after_a_login_script_that_never_finishes() {
    let (mut app, id, _login) = scripted_layout_pane();
    let now = app.clock();
    app.terminal(id).unwrap().lock().feed(b"\x1b]133;A\x07$ ");
    for seconds in [0, 29] { app.start_layout_commands(now + Duration::from_secs(seconds)); }
    assert_eq!(typed(&mut app), "");
    app.start_layout_commands(now + Duration::from_secs(30));
    assert_eq!(typed(&mut app), "build\r");
    assert!(app.tab_toast.is_none());
}

#[test]
fn typing_during_the_login_script_drops_the_layout_commands() {
    for (keys, kept) in [("\r", true), ("s", false)] {
        let (mut app, id, login) = scripted_layout_pane();
        let now = app.clock();
        app.write(id, keys.as_bytes().to_vec());
        login.store(true, std::sync::atomic::Ordering::Release);
        for seconds in [0, 1] { app.start_layout_commands(now + Duration::from_secs(seconds)); }
        assert_eq!(typed(&mut app), format!("{keys}{}", if kept { "build\r" } else { "" }));
        assert_eq!(app.tab_toast.is_some(), !kept);
    }
}

#[test]
fn answers_to_login_questions_keep_the_layout_commands() {
    for connecting in [true, false] {
        let (mut app, id, _login) = scripted_layout_pane();
        app.panes.get_mut(&id).unwrap().ssh_connecting = connecting;
        app.terminal(id).unwrap().lock().feed(if connecting { b"Login as: " } else { b"Password: " });
        app.write(id, b"secret".to_vec());
        assert_eq!(app.panes[&id].layout_commands, ["build"]);
    }
}

#[test]
fn command_placeholders_handle_already_quoted_words_and_each_shell() {
    let values = [("v".into(), "a'b | run".into())].into_iter().collect();
    for (shell, expected) in [(ShellKind::PowerShell, "use 'a''b | run'"), (ShellKind::Unix, r"use 'a'\''b | run'"), (ShellKind::Cmd, "use \"a'b | run\"")] {
        assert_eq!(expand("use \"{v}\"", &values, Some(shell)), expected);
    }
}

#[test]
fn values_inside_quoted_words_cannot_end_the_word_or_expand_substitutions() {
    let values = [("v".into(), "x\"$(y)".into())].into_iter().collect();
    assert_eq!(expand("use \"prefix{v}\"", &values, Some(ShellKind::Unix)), r#"use "prefixx\"\$(y)""#);
    assert_eq!(expand("use \"prefix{v}\"", &values, Some(ShellKind::PowerShell)), "use \"prefixx\x60\"\x60$(y)\"");
}
