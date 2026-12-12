use aster_core::profile::Profile;
use aster_platform::Platform;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

const ENGINES: [&str; 2] = ["docker", "podman"];
const SHELL: &str = "command -v bash >/dev/null && exec bash || exec sh";

fn executable(engine: &str) -> Option<PathBuf> {
    let name = format!("{engine}{}", std::env::consts::EXE_SUFFIX);
    std::env::split_paths(&std::env::var_os("PATH")?).filter(|dir| dir.is_absolute()).map(|dir| dir.join(&name)).find(|p| p.is_file())
}

pub fn available() -> bool {
    ENGINES.iter().any(|e| executable(e).is_some())
}

fn profiles(engine: &str, program: &str, text: &str) -> Vec<Profile> {
    let mut seen = std::collections::HashSet::new();
    text.lines().filter_map(|line| {
        let (id, name) = line.split_once('\t')?;
        let name = name.trim();
        if !(12..=64).contains(&id.len()) || !id.bytes().all(|b| b.is_ascii_hexdigit()) || name.is_empty() ||
            name.len() > 256 || name.chars().any(char::is_control) || !seen.insert(id) { return None; }
        Some(Profile::new(&format!("container:{engine}:{id}"), name, program, &["exec", "-it", id, "sh", "-c", SHELL]))
    }).collect()
}

pub fn discover<P: Platform>() -> Vec<Profile> {
    let deadline = Instant::now() + Duration::from_secs(3);
    let (tx, rx) = std::sync::mpsc::channel();
    for engine in ENGINES {
        let sender = tx.clone();
        let job = std::thread::Builder::new().name("aster-container-source".into()).spawn(move || {
            let Some(path) = executable(engine) else { return };
            let Some(program) = path.to_str() else { return };
            let mut command = Command::new(program);
            command.args(["ps", "--format", "{{.ID}}\t{{.Names}}"]);
            if let Some(output) = crate::process_output::read::<P>(&mut command, 1024 * 1024, deadline) {
                let _ = sender.send(profiles(engine, program, &output));
            } else {
                tracing::debug!("container discovery failed or timed out");
            }
        });
        if let Err(e) = job { tracing::warn!("container discovery: {e}"); }
    }
    drop(tx);
    let mut found = Vec::new();
    while let Ok(rows) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) { found.extend(rows); }
    found.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
    found
}

#[cfg(test)]
#[path = "../test/containers.rs"]
mod tests;
