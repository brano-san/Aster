use aster_platform::Platform;
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub fn read<P: Platform>(command: &mut Command, limit: u64, deadline: Instant) -> Option<String> {
    if Instant::now() >= deadline { return None; }
    let (stream, write) = std::io::pipe().ok()?;
    let pipe = P::child_pipe(stream).ok()?;
    let child = P::spawn_extension(command.stdin(Stdio::null()).stdout(write).stderr(Stdio::null()));
    command.stdout(Stdio::null());
    let mut child = child.ok()?;
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let reader = pipe.spawn(move |stdout| {
        let mut bytes = Vec::new();
        let value = stdout.take(limit + 1).read_to_end(&mut bytes).ok()
            .filter(|&n| n as u64 <= limit).and_then(|_| String::from_utf8(bytes).ok())
            .map(|s| s.trim_end_matches(['\r','\n']).to_owned());
        let _ = tx.send(value);
    });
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
