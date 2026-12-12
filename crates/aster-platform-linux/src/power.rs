use std::sync::mpsc::{channel, Sender};
use std::time::Duration;
use zbus::zvariant::OwnedFd;

async fn inhibit() -> zbus::Result<OwnedFd> {
    let bus = zbus::Connection::system().await?;
    let manager = zbus::Proxy::new(&bus, "org.freedesktop.login1", "/org/freedesktop/login1", "org.freedesktop.login1.Manager").await?;
    manager.call("Inhibit", &("idle:sleep", "Aster", "Transfer or command in progress", "block")).await
}

pub fn acquire() -> Option<Sender<()>> {
    let (release, wait) = channel();
    let worker = std::thread::Builder::new().name("aster-power".into()).spawn(move || {
        let run = || -> Result<(), Box<dyn std::error::Error>> {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
            let _lease = runtime.block_on(async { tokio::time::timeout(Duration::from_secs(3), inhibit()).await })??;
            let _ = wait.recv();
            Ok(())
        };
        if let Err(error) = run() { tracing::warn!("could not prevent idle sleep: {error}"); }
    });
    match worker {
        Ok(_) => Some(release),
        Err(error) => { tracing::warn!("could not start power worker: {error}"); None }
    }
}
