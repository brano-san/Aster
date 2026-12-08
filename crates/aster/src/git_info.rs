use aster_core::git_status::{parse_branch, GitInfo};
use aster_platform::Platform;
use std::process::{Command, Stdio};

fn git<P: Platform>(dir: &str, args: &[&str]) -> Option<String> {
    let mut command = Command::new("git");
    command.arg("-C").arg(dir).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).env("GIT_OPTIONAL_LOCKS", "0");
    let output = P::spawn_extension(&mut command).ok()?.wait_with_output().ok()?;
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

pub fn worktree<P: Platform>(folder: &str, branch: &str) -> Result<String, String> {
    let root = root::<P>(folder).ok_or("repository root unavailable")?;
    let (path, args) = aster_core::layout_start::worktree_args(std::path::Path::new(&root), branch).ok_or("invalid worktree path")?;
    let mut command = Command::new("git");
    command.current_dir(&root).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    let result = P::spawn_extension(&mut command).and_then(|child| child.wait_with_output()).map_err(|e| e.to_string())?;
    if !result.status.success() { return Err(String::from_utf8_lossy(&result.stderr).trim().chars().take(400).collect()); }
    Ok(path.to_string_lossy().into_owned())
}

pub fn root<P: Platform>(dir: &str) -> Option<String> {
    git::<P>(dir, &["rev-parse", "--show-toplevel"]).map(|root| root.trim_end_matches(['\r', '\n']).to_owned()).filter(|root| !root.is_empty())
}

pub fn read<P: Platform>(dir: &str) -> Option<GitInfo> {
    let head = git::<P>(dir, &["rev-parse", "--abbrev-ref", "HEAD"])?;
    let branch = parse_branch(&head)?;
    let branch = if branch == "HEAD" { git::<P>(dir, &["rev-parse", "--short", "HEAD"]).and_then(|hash| parse_branch(&hash)).unwrap_or(branch) } else { branch };
    let dirty = git::<P>(dir, &["status", "--porcelain", "--untracked-files=no"]).is_some_and(|status| !status.trim().is_empty());
    Some(GitInfo { branch, dirty })
}
