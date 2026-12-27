use aster_core::git_status::{parse_branch, GitInfo};
use aster_platform::Platform;
use std::process::Command;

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

fn query<P: Platform>(dir: &str, args: &[&str]) -> Command {
    let mut command = crate::git_command::reading::<P>(dir);
    command.args(args);
    command
}

fn git<P: Platform>(dir: &str, args: &[&str]) -> Option<String> {
    let output = crate::command_output::run::<P>(query::<P>(dir, args)).ok()?;
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

fn drain(input: &mut dyn std::io::Read) -> std::io::Result<Vec<u8>> {
    std::io::copy(input, &mut std::io::sink())?;
    Ok(Vec::new())
}

fn diagnostic(input: &mut dyn std::io::Read) -> std::io::Result<Vec<u8>> {
    let mut buffer = [0; 8192];
    let mut carry = 0;
    let mut text = String::new();
    let mut remaining = 400;
    loop {
        let n = match input.read(&mut buffer[carry..]) {
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        let end = carry + n;
        carry = 0;
        let mut chunks = buffer[..end].utf8_chunks().peekable();
        while let Some(chunk) = chunks.next() {
            let invalid = chunk.invalid();
            let partial = n != 0 && !invalid.is_empty() && chunks.peek().is_none() && std::str::from_utf8(invalid).is_err_and(|e| e.error_len().is_none());
            let replacement = (!partial && !invalid.is_empty()).then_some(char::REPLACEMENT_CHARACTER);
            for ch in chunk.valid().chars().chain(replacement) {
                if text.is_empty() && ch.is_whitespace() { continue; }
                if remaining == 0 {
                    if ch.is_whitespace() { continue; }
                    drain(input)?;
                    return Ok(text.into_bytes());
                }
                text.push(ch);
                remaining -= 1;
            }
            if partial { carry = invalid.len(); }
        }
        if n == 0 {
            text.truncate(text.trim_end().len());
            return Ok(text.into_bytes());
        }
        buffer.copy_within(end - carry..end, 0);
    }
}

fn create_worktree<P: Platform>(command: Command) -> Result<(), String> {
    let result = crate::command_output::run_filtered::<P>(command, drain, diagnostic).map_err(|error| {
        if error.kind() == std::io::ErrorKind::TimedOut { aster_core::layout_start::worktree_timeout() }
        else { error.to_string() }
    })?;
    if result.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&result.stderr).into_owned()) }
}

pub fn worktree<P: Platform>(folder: &str, branch: &str) -> Result<String, String> {
    let root = root::<P>(folder).ok_or("repository root unavailable")?;
    let (path, args) = aster_core::layout_start::worktree_args(std::path::Path::new(&root), branch).ok_or("invalid worktree path")?;
    let mut command = crate::git_command::command::<P>(&root);
    command.args(args);
    create_worktree::<P>(command)?;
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
    let mut changes = crate::git_command::changes::<P>(dir).ok()?;
    changes.args(["status", "--porcelain", "--untracked-files=no", "--ignore-submodules=dirty"]);
    let output = status_output::<P>(changes).ok()?;
    output.status.success().then_some(GitInfo { branch, dirty: !output.stdout.is_empty() })
}

#[cfg(test)]
#[path = "../test/git_info.rs"]
mod tests;
