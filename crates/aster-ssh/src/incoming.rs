use russh::{client, Channel};
use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{watch, Semaphore};

struct Route {
    host: String,
    port: u16,
    live: watch::Sender<()>,
}

pub(super) struct Openings {
    routes: Mutex<HashMap<(String, u32), Route>>,
    agent: watch::Sender<()>,
    slots: Arc<Semaphore>,
}

impl Default for Openings {
    fn default() -> Self {
        Self { routes: Mutex::default(), agent: watch::channel(()).0, slots: Arc::new(Semaphore::new(16)) }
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

    pub fn relay<S>(&self, channel: Channel<client::Msg>, reply: client::ChannelOpenHandle, route: Option<watch::Receiver<()>>, connect: impl Future<Output = std::io::Result<S>> + Send + 'static)
    where S: AsyncRead + AsyncWrite + Unpin + Send + 'static {
        let mut live = route.unwrap_or_else(|| self.agent.subscribe());
        let Ok(slot) = self.slots.clone().try_acquire_owned() else { return };
        tokio::spawn(async move {
            let mut local = tokio::select! {
                biased;
                _ = live.changed() => return,
                result = tokio::time::timeout(Duration::from_secs(10), connect) => match result {
                    Ok(Ok(stream)) if matches!(live.has_changed(), Ok(false)) => stream,
                    _ => return,
                },
            };
            reply.accept().await;
            drop(slot);
            let mut stream = channel.into_stream();
            let _ = tokio::io::copy_bidirectional(&mut stream, &mut local).await;
        });
    }
}

#[cfg(test)]
#[path = "../test/incoming.rs"]
mod tests;
