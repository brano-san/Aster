use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::UnboundedSender;
use crate::socks::{Handshake, Step};

pub use aster_proto::ssh_forward::{parse, Forward};

const FIRST_ACCEPT_DELAY: Duration = Duration::from_millis(5);
const LONGEST_ACCEPT_DELAY: Duration = Duration::from_secs(1);
#[cfg(windows)]
const EXHAUSTED_OR_PROTOCOL: &[i32] = &[10024, 10055];
#[cfg(target_os = "linux")]
const EXHAUSTED_OR_PROTOCOL: &[i32] = &[23, 24, 64, 71, 92, 95, 105, 112];
#[cfg(not(any(windows, target_os = "linux")))]
const EXHAUSTED_OR_PROTOCOL: &[i32] = &[23, 24, 55, 100];

pub trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

pub(crate) async fn pump(a: &mut (impl AsyncRead + AsyncWrite + Unpin), b: &mut (impl AsyncRead + AsyncWrite + Unpin)) -> std::io::Result<()> {
    tokio::io::copy_bidirectional(a, b).await.map(|_| ())
}
pub type Opened = Pin<Box<dyn Future<Output = Result<Box<dyn Stream>, String>> + Send>>;
pub trait Opener: Send + Sync + 'static { fn open(&self, host: String, port: u16) -> Opened; }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Listening { forward: Forward, port: u16 },
    Failed { forward: Forward, error: String },
    Opened { forward: Forward, host: String, port: u16 },
    Refused { forward: Forward, host: String, port: u16, error: String },
}

pub struct Running { listener: Arc<Mutex<Option<TcpListener>>>, wake: Arc<tokio::sync::Notify> }
impl Running {
    pub fn stop(&self) { self.listener.lock().unwrap().take(); self.wake.notify_one(); }
}
impl Drop for Running { fn drop(&mut self) { self.stop(); } }

pub async fn start(forward: Forward, opener: Arc<dyn Opener>, events: UnboundedSender<Event>) -> Running {
    let report = events.clone();
    let target = forward.clone();
    match listen(forward.clone(), opener, Some(events.clone()), move |error| {
        let _ = report.send(Event::Failed { forward: target, error });
    }).await {
        Ok((running, _)) => running,
        Err(error) => {
            let _ = events.send(Event::Failed { forward, error });
            Running { listener: Arc::new(Mutex::new(None)), wake: Arc::default() }
        }
    }
}

pub(super) async fn listen(forward: Forward, opener: Arc<dyn Opener>, events: Option<UnboundedSender<Event>>, failed: impl FnOnce(String) + Send + 'static) -> Result<(Running, u16), String> {
    let (bind, port) = match &forward {
        Forward::Local { bind, port, .. } | Forward::Dynamic { bind, port } => (bind, *port),
        Forward::Remote { .. } => return Err("remote forwards are started by the session".into()),
    };
    let listener = TcpListener::bind((bind.as_str(), port)).await.map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let running = Running { listener: Arc::new(Mutex::new(Some(listener))), wake: Arc::default() };
    if let Some(tx) = &events { let _ = tx.send(Event::Listening { forward: forward.clone(), port }); }
    let shared = running.listener.clone(); let wake = running.wake.clone();
    tokio::spawn(async move {
        let failure = accept_connections(|cx| {
            let guard = shared.lock().unwrap();
            match guard.as_ref() {
                Some(listener) => listener.poll_accept(cx).map(|accepted| Some(accepted.map(|(socket, _)| socket))),
                None => Poll::Ready(None),
            }
        }, &wake, |socket| {
            let forward = forward.clone(); let opener = opener.clone(); let events = events.clone();
            tokio::spawn(async move { handle(socket, forward, opener, events).await; });
        }).await;
        if let Some(error) = failure { failed(error); }
        shared.lock().unwrap().take();
    });
    Ok((running, port))
}

async fn accept_connections<T>(mut accept: impl FnMut(&mut Context<'_>) -> Poll<Option<std::io::Result<T>>>, wake: &tokio::sync::Notify, mut serve: impl FnMut(T)) -> Option<String> {
    let mut failures = 0u32;
    loop {
        let accepted = tokio::select! { biased; _ = wake.notified() => return None, accepted = std::future::poll_fn(&mut accept) => accepted? };
        let error = match accepted {
            Ok(socket) => { failures = 0; serve(socket); continue; }
            Err(error) if is_temporary(&error) => error,
            Err(error) => return Some(error.to_string()),
        };
        if failures == 0 { tracing::warn!("port forward could not accept a connection: {error}"); }
        let delay = LONGEST_ACCEPT_DELAY.min(FIRST_ACCEPT_DELAY * (1 << failures.min(10)));
        failures += 1;
        tokio::select! { biased; _ = wake.notified() => return None, _ = tokio::time::sleep(delay) => {} }
    }
}

fn is_temporary(error: &std::io::Error) -> bool {
    use std::io::ErrorKind::{ConnectionAborted, ConnectionReset, HostUnreachable, Interrupted, NetworkDown, NetworkUnreachable, OutOfMemory, TimedOut, WouldBlock};
    matches!(error.kind(), ConnectionAborted | ConnectionReset | HostUnreachable | Interrupted | NetworkDown | NetworkUnreachable | OutOfMemory | TimedOut | WouldBlock)
        || error.raw_os_error().is_some_and(|code| EXHAUSTED_OR_PROTOCOL.contains(&code))
}

async fn negotiate(socket: &mut TcpStream) -> std::io::Result<Option<(Handshake, String, u16)>> {
    let mut handshake = Handshake::new(); let mut bytes = [0; 2048];
    loop {
        let n = socket.read(&mut bytes).await?;
        if n == 0 { return Ok(None); }
        for step in handshake.feed(&bytes[..n]) {
            match step {
                Step::Reply(reply) => socket.write_all(&reply).await?,
                Step::Fail(reply) => { socket.write_all(&reply).await?; return Ok(None); }
                Step::Connect { host, port } => return Ok(Some((handshake, host, port))),
                Step::More => {}
            }
        }
    }
}

async fn handle(mut socket: TcpStream, forward: Forward, opener: Arc<dyn Opener>, events: Option<UnboundedSender<Event>>) {
    let (mut handshake, host, port) = match &forward {
        Forward::Local { host, host_port, .. } => (None, host.clone(), *host_port),
        Forward::Dynamic { .. } => {
            match tokio::time::timeout(Duration::from_secs(10), negotiate(&mut socket)).await {
                Ok(Ok(Some((handshake, host, port)))) => (Some(handshake), host, port),
                _ => return,
            }
        }
        Forward::Remote { .. } => return,
    };
    match opener.open(host.clone(), port).await {
        Ok(mut stream) => {
            if let Some(tx) = events { let _ = tx.send(Event::Opened { forward, host, port }); }
            if let Some(handshake) = &mut handshake {
                if socket.write_all(&handshake.success()).await.is_err() || stream.write_all(&handshake.rest()).await.is_err() { return; }
            }
            let _ = pump(&mut socket, &mut stream).await;
        }
        Err(error) => {
            if let Some(tx) = events { let _ = tx.send(Event::Refused { forward, host, port, error }); }
            if let Some(handshake) = handshake { let _ = socket.write_all(&handshake.failure()).await; }
        }
    }
}

#[cfg(test)]
#[path = "../test/forward.rs"]
mod tests;
