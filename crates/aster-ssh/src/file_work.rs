use std::sync::Arc;
use tokio::sync::{Notify, Semaphore};

static SLOTS: std::sync::LazyLock<Arc<Semaphore>> = std::sync::LazyLock::new(|| Arc::new(Semaphore::new(8)));

#[cfg(test)]
tokio::task_local! { pub(crate) static TEST_SLOTS: Arc<Semaphore>; }

fn slots() -> Arc<Semaphore> {
    #[cfg(test)]
    if let Ok(local) = TEST_SLOTS.try_with(Arc::clone) { return local; }
    SLOTS.clone()
}

pub(crate) async fn run<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    let permit = slots().acquire_owned().await.map_err(|e| e.to_string())?;
    execute(permit, work).await
}

async fn execute<T: Send + 'static>(permit: tokio::sync::OwnedSemaphorePermit, work: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
    }).await.map_err(|e| e.to_string())
}

pub(crate) async fn cancellable<T: Send + 'static>(cancel: Option<&Notify>, work: impl FnOnce(&Notify) -> Result<T, String> + Send + 'static) -> Result<T, String> {
    with_slots(slots(), cancel, work).await
}

pub(crate) async fn listing<T: Send + 'static>(cancel: &Notify, work: impl FnOnce(&Notify) -> Result<T, String> + Send + 'static) -> Result<T, String> {
    static LISTINGS: std::sync::LazyLock<Arc<Semaphore>> = std::sync::LazyLock::new(|| Arc::new(Semaphore::new(2)));
    with_slots(LISTINGS.clone(), Some(cancel), work).await
}

async fn with_slots<T: Send + 'static>(pool: Arc<Semaphore>, cancel: Option<&Notify>, work: impl FnOnce(&Notify) -> Result<T, String> + Send + 'static) -> Result<T, String> {
    let acquire = async { pool.acquire_owned().await.map_err(|e| e.to_string()) };
    let permit = match cancel {
        Some(cancel) => crate::sftp::until_cancelled(cancel, acquire).await?,
        None => acquire.await?,
    };
    let stop = Arc::new(Notify::new());
    let signal = stop.clone();
    let job = execute(permit, move || {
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
