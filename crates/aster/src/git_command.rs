use aster_platform::Platform;
use std::path::Path;
use std::process::{Command, Stdio};

pub fn command<P: Platform>(dir: impl AsRef<Path>) -> Command {
    let mut command = P::hidden_command("git");
    command.arg("-C").arg(dir.as_ref()).args(["-c", "core.fsmonitor=false", "-c", "safe.bareRepository=explicit"]).stdin(Stdio::null());
    command
}

pub fn reading<P: Platform>(dir: impl AsRef<Path>) -> Command {
    let mut command = command::<P>(dir);
    command.env("GIT_OPTIONAL_LOCKS", "0");
    command
}

#[cfg(test)]
#[path = "../test/git_command.rs"]
mod tests;
