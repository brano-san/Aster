use super::*;

fn ready(command: &str, message: &str, shell: ShellKind) -> Option<String> {
    match suggest(command, message, shell) { Some(Offer::Ready(text)) => Some(text), _ => None }
}

#[test]
fn git_typo_preserves_arguments_and_known_subcommands() {
    assert_eq!(ready("git statsu --short", "", ShellKind::Unix).as_deref(), Some("git status --short"));
    assert_eq!(ready("git status", "", ShellKind::Unix), None);
}

#[test]
fn missing_directory_keeps_quoted_paths_and_uses_shell_syntax() {
    assert_eq!(ready("cd 'new folder'", "No such file", ShellKind::Unix).as_deref(), Some("mkdir -p 'new folder' && cd 'new folder'"));
    assert_eq!(ready("cd logs", "Cannot find path", ShellKind::PowerShell).as_deref(), Some("New-Item -ItemType Directory -Path logs && cd logs"));
    assert!(ready("cd $(other)", "No such file", ShellKind::Unix).is_none());
}

#[test]
fn permission_errors_offer_elevation_only_in_a_posix_shell() {
    assert_eq!(ready("install sample", "Permission denied", ShellKind::Unix).as_deref(), Some("sudo install sample"));
    assert!(ready("install sample", "Permission denied", ShellKind::PowerShell).is_none());
}

#[test]
fn missing_program_requests_a_bounded_name_match() {
    for msg in ["command not found", "is not recognized"] {
        assert!(matches!(suggest("buid docs", msg, ShellKind::Unix), Some(Offer::Looking(_))));
    }
    assert_eq!(closest("buid", ["build", "tool"].into_iter()), Some("build"));
    assert_eq!(closest("unknown", ["build", "tool"].into_iter()), None);
}

#[test]
fn upstream_uses_only_a_single_printed_branch_argument() {
    assert_eq!(ready("git push", "no upstream\n  git push --set-upstream origin feature/x", ShellKind::Unix).as_deref(), Some("git push --set-upstream origin feature/x"));
    assert!(ready("git push", "no upstream\n git push --set-upstream origin x;echo", ShellKind::Unix).is_none());
}
