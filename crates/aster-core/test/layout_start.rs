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
