use crossbeam_channel::{bounded, select, Sender};
use std::io::{self, ErrorKind};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

type Job = Box<dyn FnOnce() + Send>;

fn workers() -> &'static Sender<Job> {
    static QUEUE: OnceLock<Sender<Job>> = OnceLock::new();
    QUEUE.get_or_init(|| {
        let (send, receive) = bounded::<Job>(64);
        for _ in 0..4 {
            let jobs = receive.clone();
            if thread::Builder::new().name("net-connect".into()).spawn(move || {
                while let Ok(job) = jobs.recv() { job(); }
            }).is_err() { break; }
        }
        send
    })
}

#[derive(Default)]
pub(super) struct Cancel {
    wake: OnceLock<Sender<()>>,
    closed: std::sync::atomic::AtomicBool,
}

impl Cancel {
    pub(super) fn close(&self) {
        self.closed.store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(wake) = self.wake.get() { let _ = wake.try_send(()); }
    }

    fn remaining(&self, deadline: Instant) -> io::Result<Duration> {
        if self.closed.load(std::sync::atomic::Ordering::SeqCst) { return Err(ErrorKind::Interrupted.into()); }
        deadline.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()).ok_or_else(|| ErrorKind::TimedOut.into())
    }
}

pub(super) fn connect(host: String, port: u16, stop: Arc<Cancel>, timeout: Duration) -> io::Result<TcpStream> {
    dial(stop, timeout, move || (host, port).to_socket_addrs(), TcpStream::connect_timeout)
}

fn dial<I: Iterator<Item = SocketAddr>>(stop: Arc<Cancel>, timeout: Duration,
    resolve: impl FnOnce() -> io::Result<I> + Send + 'static,
    mut attempt: impl FnMut(&SocketAddr, Duration) -> io::Result<TcpStream> + Send + 'static,
) -> io::Result<TcpStream> {
    let deadline = Instant::now() + timeout;
    let (wake, cancel) = bounded(1);
    stop.wake.set(wake).map_err(|_| io::Error::other("connection already started"))?;
    stop.remaining(deadline)?;
    let (send, receive) = bounded(1);
    let worker = stop.clone();
    let job: Job = Box::new(move || {
        let result = (|| {
            worker.remaining(deadline)?;
            let addresses = resolve()?;
            worker.remaining(deadline)?;
            let mut last = io::Error::new(ErrorKind::NotFound, "the host name did not resolve");
            for target in addresses {
                match attempt(&target, worker.remaining(deadline)?) {
                    Ok(stream) => return Ok(stream),
                    Err(error) => last = error,
                }
            }
            Err(last)
        })();
        let _ = send.send(result);
    });
    let queue = workers();
    select! {
        send(queue, job) -> result => result.map_err(|_| io::Error::other("connection workers unavailable"))?,
        recv(cancel) -> _ => return Err(ErrorKind::Interrupted.into()),
        default(stop.remaining(deadline)?) => return Err(ErrorKind::TimedOut.into()),
    }
    select! {
        recv(receive) -> result => result.map_err(|_| io::Error::other("connection worker stopped"))?,
        recv(cancel) -> _ => Err(ErrorKind::Interrupted.into()),
        default(stop.remaining(deadline)?) => Err(ErrorKind::TimedOut.into()),
    }
}

#[cfg(test)]
#[path = "../test/connect.rs"]
mod tests;
