use crate::secrets::{SecretUse, WindowSecrets};
use aster_core::env_sets::{valid_value, Set, Shell, Value};
use aster_platform::Platform;
use std::collections::BTreeMap;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(10);

pub struct Prepared {
    pub command: String,
    pub reads: Vec<(String, String)>,
}

pub fn prepare<P: Platform>(shell: Shell, set: Set, secrets: WindowSecrets) -> Option<Prepared> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let mut statements = Vec::new();
    let mut reads = Vec::new();
    if shell == Shell::Cmd && set.vars.values().any(|v| !matches!(v, Value::Literal(_))) { return None; }
    let mut commands = command_values(&set, command_value::<P>)?;
    for (name, spec) in set.vars {
        let value = match spec {
            Value::Literal(value) => { statements.push(shell.literal(&name, &value)?); continue; }
            Value::Vault { vault } => {
                let (tx, rx) = std::sync::mpsc::sync_channel(1);
                secrets.use_secret(SecretUse::ReadNamed(vault), move |result| { let _ = tx.send(result); });
                receive(rx, Instant::now() + TIMEOUT)?.ok()??
            }
            Value::Command { .. } => commands.remove(&name)?,
        };
        if !valid_value(&value) { return None; }
        if value.is_empty() { statements.push(shell.literal(&name, "")?); continue; }
        let marker = format!("Aster-{:x}", NEXT.fetch_add(1, Ordering::Relaxed));
        statements.push(shell.read(&name, &marker)?);
        reads.push((marker, value));
    }
    let mut command = statements.join(shell.separator());
    if !reads.is_empty() && shell == Shell::Posix && !command.starts_with(' ') { command.insert(0, ' '); }
    command.push('\r');
    Some(Prepared { command, reads })
}

fn receive<T>(rx: std::sync::mpsc::Receiver<T>, deadline: Instant) -> Option<T> {
    rx.recv_timeout(deadline.checked_duration_since(Instant::now())?).ok()
}

fn command_values(set: &Set, run: impl Fn(&str, Instant) -> Option<String> + Clone + Send + 'static) -> Option<BTreeMap<String, String>> {
    let deadline = Instant::now() + TIMEOUT;
    let mut jobs = Vec::new();
    for (name, value) in &set.vars {
        let Value::Command { command } = value else { continue };
        let command = command.clone();
        let run = run.clone();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        std::thread::Builder::new().name("aster-env-command".into()).spawn(move || {
            let _ = tx.send(run(&command, deadline));
        }).ok()?;
        jobs.push((name.clone(), rx));
    }
    jobs.into_iter().map(|(name, rx)| Some((name, receive(rx, deadline)??))).collect()
}

fn command_value<P: Platform>(command: &str, deadline: Instant) -> Option<String> {
    if Instant::now() >= deadline { return None; }
    let args = aster_core::settings::split_args(command);
    let (program, args) = args.split_first()?;
    crate::process_output::read::<P>(Command::new(program).args(args), 65538, deadline).filter(|s| valid_value(s))
}

#[cfg(test)]
#[path = "../test/environment_set.rs"]
mod tests;
