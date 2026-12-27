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

pub fn changes<P: Platform>(dir: impl AsRef<Path>) -> std::io::Result<Command> {
    let mut keys = reading::<P>(&dir);
    keys.args(["config", "--null", "--name-only", "--list"]);
    let output = crate::command_output::run::<P>(keys)?;
    if !output.status.success() { return Err(std::io::Error::other("git config failed")); }
    let mut drivers = std::collections::BTreeSet::new();
    for key in output.stdout.split(|&byte| byte == 0) {
        let Some(key) = key.strip_prefix(b"filter.") else { continue };
        let key = std::str::from_utf8(key).map_err(|_| std::io::ErrorKind::InvalidData)?;
        let Some((name, "clean" | "process")) = key.rsplit_once('.') else { continue };
        if name.contains('=') { return Err(std::io::ErrorKind::InvalidData.into()); }
        drivers.insert(name);
    }
    let mut command = reading::<P>(dir);
    command.args(["-c", "diff.submodule=short"]);
    for name in drivers {
        for field in ["clean=", "process=", "required=false"] {
            command.arg("-c").arg(format!("filter.{name}.{field}"));
        }
    }
    Ok(command)
}

#[cfg(test)]
#[path = "../test/git_command.rs"]
mod tests;
