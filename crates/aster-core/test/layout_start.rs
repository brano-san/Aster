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
    layout.substitute(&values);
    assert!(layout.options().params.is_empty());
    let ProfileLayout::Split { a, b, .. } = layout else { panic!() };
    assert!(b.options().focus);
    let ProfileLayout::Pane { cwd, options, .. } = *a else { panic!() };
    assert_eq!(cwd.as_deref(), Some("/project/{two}"));
    assert_eq!(options.title.as_deref(), Some("Editing {two}"));
    assert_eq!(options.commands, ["build {two}", "echo {unknown}"]);
}

#[test]
fn worktree_uses_sibling_directory_and_separate_arguments() {
    let repo = std::path::Path::new("projects").join("local repo");
    let (path, args) = worktree_args(&repo, "topic/docs").unwrap();
    assert_eq!(path, repo.with_file_name("local repo-topic-docs"));
    assert_eq!(args, ["worktree", "add", "-b", "topic/docs", "--", path.to_str().unwrap()]);
    for branch in ["-other", "../outside", "a//b", "a.lock", "a;tool", "a b"] { assert!(worktree_args(&repo, branch).is_none()); }
}
