use aster_core::app::{Progress, ProgressState};
use aster_platform::WindowId;
use std::collections::BTreeMap;
use std::sync::OnceLock;
use tokio::sync::watch;
use zbus::zvariant::Value;

type Windows = BTreeMap<WindowId, Progress>;
static WINDOWS: OnceLock<watch::Sender<Windows>> = OnceLock::new();

pub fn set(window: WindowId, progress: Option<Progress>) {
    if progress.is_none() && WINDOWS.get().is_none() { return; }
    let sender = WINDOWS.get_or_init(|| {
        let (sender, receiver) = watch::channel(Windows::new());
        let job = std::thread::Builder::new().name("aster-launcher".into()).spawn(move || {
            if let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() { runtime.block_on(publish(receiver)); }
        });
        if let Err(error) = job { tracing::debug!("launcher progress unavailable: {error}"); }
        sender
    });
    sender.send_if_modified(|values| match progress {
        Some(p) => values.insert(window, p) != Some(p),
        None => values.remove(&window).is_some(),
    });
}

async fn publish(mut receiver: watch::Receiver<Windows>) {
    let mut connection = None;
    while receiver.changed().await.is_ok() {
        let progress = receiver.borrow_and_update().values().max_by_key(|p| (p.state == ProgressState::Error, p.percent)).copied();
        let properties = std::collections::HashMap::from([
            ("progress-visible", Value::from(progress.is_some())),
            ("progress", Value::from(progress.map_or(0.0, |p| f64::from(p.percent) / 100.0))),
            ("urgent", Value::from(progress.is_some_and(|p| p.state == ProgressState::Error))),
        ]);
        connection = crate::desktop::bus_call(std::time::Duration::from_secs(3), async {
            let bus = match connection.take() {
                Some(bus) => bus,
                None => zbus::Connection::session().await?,
            };
            bus.emit_signal(None::<&str>, "/org/aster/Launcher", "com.canonical.Unity.LauncherEntry", "Update", &("application://aster.desktop", properties)).await?;
            Ok(bus)
        }).await.ok();
    }
}
