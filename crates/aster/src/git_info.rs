use aster_core::git_status::{parse_branch, GitInfo};
use aster_platform::Platform;
use std::process::{Command, Stdio};

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

fn dirty(reader: &mut dyn std::io::Read) -> std::io::Result<Vec<u8>> {
    let mut buffer = [0; 8192];
    let mut changed = false;
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => return Ok(if changed { vec![b'*'] } else { Vec::new() }),
            Ok(n) => changed |= !buffer[..n].trim_ascii().is_empty(),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
}

fn status_output<P: Platform>(command: Command) -> std::io::Result<std::process::Output> {
    crate::command_output::run_with::<P>(command, dirty)
}

fn query(dir: &str, args: &[&str]) -> Command {
    let mut command = Command::new("git");
    command.arg("-C").arg(dir).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).env("GIT_OPTIONAL_LOCKS", "0");
    command
}

fn git<P: Platform>(dir: &str, args: &[&str]) -> Option<String> {
    let output = crate::command_output::run::<P>(query(dir, args)).ok()?;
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

pub fn read<P: Platform>(dir: &str, cancelled: Arc<AtomicBool>) -> Option<GitInfo> {
    crate::command_output::within(std::time::Duration::from_secs(30), move || cancelled.load(Ordering::Acquire), || status::<P>(dir))
}

fn status<P: Platform>(dir: &str) -> Option<GitInfo> {
    let head = git::<P>(dir, &["rev-parse", "--abbrev-ref", "HEAD"])?;
    let branch = parse_branch(&head)?;
    let branch = if branch == "HEAD" { git::<P>(dir, &["rev-parse", "--short", "HEAD"]).and_then(|hash| parse_branch(&hash)).unwrap_or(branch) } else { branch };
    let output = status_output::<P>(query(dir, &["status", "--porcelain", "--untracked-files=no"])).ok()?;
    output.status.success().then_some(GitInfo { branch, dirty: !output.stdout.is_empty() })
}

#[cfg(test)]
#[path = "../test/git_info.rs"]
mod tests;
