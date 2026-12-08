use crate::secrets::{SecretUse, WindowSecrets};
use aster_core::env_sets::{valid_value, Set, Shell, Value};
use aster_platform::Platform;
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

pub struct Prepared {
    pub command: String,
    pub reads: Vec<(String, String)>,
}

pub fn prepare<P: Platform>(shell: Shell, set: Set, secrets: WindowSecrets) -> Option<Prepared> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let mut statements = Vec::new();
    let mut reads = Vec::new();
    for (name, spec) in set.vars {
        let value = match spec {
            Value::Literal(value) => {
                if let Some(line) = shell.literal(&name, &value) { statements.push(line); continue; }
                value
            }
            Value::Vault { vault } => {
                let (tx, rx) = std::sync::mpsc::sync_channel(1);
                secrets.use_secret(SecretUse::ReadNamed(vault), move |result| { let _ = tx.send(result); });
                rx.recv().ok()?.ok()??
            }
            Value::Command { command } => command_value::<P>(&command, Duration::from_secs(10))?,
        };
        if !valid_value(&value) { return None; }
        if value.is_empty() { statements.push(shell.literal(&name, "")?); continue; }
        let marker = format!("Aster-{:x}", NEXT.fetch_add(1, Ordering::Relaxed));
        statements.push(shell.read(&name, &marker));
        reads.push((marker, value));
    }
    let mut command = statements.join(shell.separator());
    if !reads.is_empty() && shell == Shell::Posix && !command.starts_with(' ') { command.insert(0, ' '); }
    command.push('\r');
    Some(Prepared { command, reads })
}

fn command_value<P: Platform>(command: &str, timeout: Duration) -> Option<String> {
    let args = aster_core::settings::split_args(command);
    let (program, args) = args.split_first()?;
    let mut child = P::spawn_extension(Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null())).ok()?;
    let stdout = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let reader = std::thread::Builder::new().name("aster-env-value".into()).spawn(move || {
        let mut bytes = Vec::new();
        let value = stdout.take(65539).read_to_end(&mut bytes).ok()
            .and_then(|_| String::from_utf8(bytes).ok())
            .map(|s| s.trim_end_matches(['\r','\n']).to_owned()).filter(|s| valid_value(s));
        let _ = tx.send(value);
    });
    let deadline = Instant::now()+timeout;
    while reader.is_ok() && Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(status)) => return status.success().then(|| rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).ok().flatten()).flatten(),
            Ok(None) => std::thread::sleep(Duration::from_millis(15)),
            Err(_) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

#[cfg(test)]
#[path = "../test/environment_set.rs"]
mod tests;
