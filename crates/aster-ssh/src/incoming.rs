use russh::{client, Channel};
use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{watch, Semaphore};

pub(super) type Slot = Arc<tokio::sync::OwnedSemaphorePermit>;

struct Route {
    host: String,
    port: u16,
    live: watch::Sender<()>,
}

pub(super) struct Openings {
    routes: Mutex<HashMap<(String, u32), Route>>,
    agent: watch::Sender<()>,
    slots: Arc<Semaphore>,
    #[cfg(test)]
    pub no_timeout: std::sync::atomic::AtomicBool,
}

impl Default for Openings {
    fn default() -> Self {
        Self { #[cfg(test)] no_timeout: Default::default(), routes: Mutex::default(), agent: watch::channel(()).0, slots: Arc::new(Semaphore::new(16)) }
    }
}

impl Openings {
    pub fn register(&self, bind: &str, port: u32, host: &str, target: u16) {
        let route = Route { host: host.into(), port: target, live: watch::channel(()).0 };
        self.routes.lock().unwrap().insert((bind.into(), port), route);
    }

    pub fn remove(&self, bind: &str, port: u32) {
        self.routes.lock().unwrap().remove(&(bind.into(), port));
    }

    pub fn close(&self) {
        self.slots.close();
        self.agent.send_replace(());
        self.routes.lock().unwrap().clear();
    }

    pub fn target(&self, address: &str, port: u32) -> Option<(String, u16, watch::Receiver<()>)> {
        let targets = self.routes.lock().ok()?;
        let route = targets.get(&(address.to_owned(), port)).or_else(|| {
            let ip = address.parse::<std::net::IpAddr>().ok()?;
            targets.get(&(if ip.is_ipv4() { "0.0.0.0" } else { "::" }.into(), port))
                .or_else(|| ip.is_loopback().then(|| targets.get(&("localhost".into(), port))).flatten())
        })?;
        Some((route.host.clone(), route.port, route.live.subscribe()))
    }

    pub fn relay<S, F>(&self, channel: Channel<client::Msg>, reply: client::ChannelOpenHandle, route: Option<watch::Receiver<()>>, connect: impl FnOnce(Slot) -> F)
    where F: Future<Output = std::io::Result<S>> + Send + 'static, S: AsyncRead + AsyncWrite + Unpin + Send + 'static {
        let live = route.unwrap_or_else(|| self.agent.subscribe());
        let Ok(slot) = self.slots.clone().try_acquire_owned() else { return };
        let closed = self.agent.subscribe();
        let slot = Arc::new(slot);
        let connect = connect(slot.clone());
        let timeout = Some(Duration::from_secs(10));
        #[cfg(test)]
        let timeout = timeout.filter(|_| !self.no_timeout.load(std::sync::atomic::Ordering::SeqCst));
        tokio::spawn(exchange(live, closed, slot, timeout, connect, async move {
            reply.accept().await;
            channel.into_stream()
        }));
    }
}

async fn exchange<S: AsyncRead + AsyncWrite + Unpin, R: AsyncRead + AsyncWrite + Unpin>(
    mut live: watch::Receiver<()>, mut closed: watch::Receiver<()>, slot: Slot,
    timeout: Option<Duration>, connect: impl Future<Output = std::io::Result<S>>, accept: impl Future<Output = R>,
) {
    let deadline = async {
        match timeout {
            Some(delay) => tokio::time::sleep(delay).await,
            None => std::future::pending().await,
        }
    };
    let last = live.clone();
    let established = tokio::select! {
        biased;
        _ = closed.changed() => return,
        _ = live.changed() => return,
        _ = deadline => return,
        result = async {
            let local = connect.await.ok()?;
            if !matches!(last.has_changed(), Ok(false)) { return None; }
            Some((local, accept.await))
        } => result,
    };
    drop(slot);
    let Some((mut local, mut stream)) = established else { return };
    tokio::select! {
        biased;
        _ = closed.changed() => {}
        _ = tokio::io::copy_bidirectional(&mut stream, &mut local) => {}
    }
}

#[cfg(windows)]
pub(super) async fn blocking_open<T: Send + 'static>(slot: Slot, open: impl FnOnce() -> std::io::Result<T> + Send + 'static) -> std::io::Result<T> {
    tokio::task::spawn_blocking(move || {
        let _slot = slot;
        open()
    }).await.map_err(std::io::Error::other)?
}

#[cfg(test)]
#[path = "../test/incoming.rs"]
mod tests;
