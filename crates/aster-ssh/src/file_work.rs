use std::sync::Arc;
use tokio::sync::{Notify, Semaphore};

static SLOTS: Semaphore = Semaphore::const_new(8);

pub(crate) async fn run<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    let permit = SLOTS.acquire().await.map_err(|e| e.to_string())?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
    }).await.map_err(|e| e.to_string())
}

pub(crate) async fn cancellable<T: Send + 'static>(cancel: Option<&Notify>, work: impl FnOnce(&Notify) -> Result<T, String> + Send + 'static) -> Result<T, String> {
    let stop = Arc::new(Notify::new());
    let signal = stop.clone();
    let job = run(move || {
        if crate::sftp::cancelled(&signal) { return Err("cancelled".into()); }
        work(&signal)
    });
    tokio::pin!(job);
    if let Some(cancel) = cancel {
        tokio::select! {
            biased;
            _ = cancel.notified() => {
                cancel.notify_one();
                stop.notify_one();
            }
            result = &mut job => return result?,
        }
    }
    job.await?
}

#[cfg(test)]
#[path = "../test/file_work.rs"]
mod tests;
