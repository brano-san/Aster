use super::*;

fn ready(command: &str, message: &str, shell: &str) -> Option<String> {
    match suggest(command, message, shell) { Some(Offer::Ready(text)) => Some(text), _ => None }
}

#[test]
fn git_typo_preserves_arguments_and_known_subcommands() {
    assert_eq!(ready("git statsu --short", "'statsu' is not a git command", "sh").as_deref(), Some("git status --short"));
    assert_eq!(ready("git statsu --short", "alias failed", "sh"), None);
    assert_eq!(ready("git status", "", "sh"), None);
}

#[test]
fn missing_directory_keeps_quoted_paths_and_uses_shell_syntax() {
    assert_eq!(ready("cd 'new folder'", "No such file", "sh").as_deref(), Some("mkdir -p 'new folder' && cd 'new folder'"));
    assert_eq!(ready("cd logs", "Cannot find path", "pwsh").as_deref(), Some("New-Item -ItemType Directory -Path logs && cd logs"));
    assert!(ready("cd $(other)", "No such file", "sh").is_none());
}

#[test]
fn permission_errors_offer_elevation_only_in_a_posix_shell() {
    assert_eq!(ready("install sample", "Permission denied", "sh").as_deref(), Some("sudo install sample"));
    assert!(ready("install sample", "Permission denied", "pwsh").is_none());
}

#[test]
fn distance_reuses_rows_across_lengths_and_transpositions() {
    let mut rows = [[usize::MAX; MAX_WORD + 1]; 3];
    let long = "a".repeat(80);
    let different = "a".repeat(79) + "b";
    let too_long = "a".repeat(81);
    assert_eq!(distance(long.as_bytes(), different.as_bytes(), &mut rows), 1);
    assert_eq!(distance(b"x", b"X", &mut rows), 0);
    assert_eq!(distance(b"bac", b"Abc", &mut rows), 1);
    assert_eq!(closest(&long, [too_long.as_str(), &different].into_iter()), Some(different.as_str()));
    assert_eq!(closest(&too_long, [long.as_str()].into_iter()), None);
    for names in [["abd", "abc", "ab"], ["ab", "abc", "abd"]] {
        assert_eq!(closest("abx", names.into_iter()), Some("ab"));
        assert_eq!(closest("ABC", names.into_iter()), None);
    }
}

#[test]
fn missing_program_requests_a_bounded_name_match() {
    for msg in ["command not found", "is not recognized"] {
        assert!(matches!(suggest("buid docs", msg, "sh"), Some(Offer::Looking(_))));
    }
    assert_eq!(closest("buid", ["build", "tool"].into_iter()), Some("build"));
    assert_eq!(closest("unknown", ["build", "tool"].into_iter()), None);
}

#[test]
fn upstream_uses_only_a_single_printed_branch_argument() {
    assert_eq!(ready("git push", "no upstream\n  git push --set-upstream origin feature/x", "sh").as_deref(), Some("git push --set-upstream origin feature/x"));
    assert!(ready("git push", "no upstream\n git push --set-upstream origin x;echo", "sh").is_none());
}
