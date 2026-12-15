use crossbeam_channel::{bounded, select, Sender};
use std::io::{self, ErrorKind};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

type Job = Box<dyn FnOnce() + Send>;

fn pool(queue: &OnceLock<Sender<Job>>, mut launch: impl FnMut(crossbeam_channel::Receiver<Job>) -> io::Result<()>) -> io::Result<Sender<Job>> {
    static START: std::sync::Mutex<()> = std::sync::Mutex::new(());
    if let Some(send) = queue.get() { return Ok(send.clone()); }
    let _guard = START.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(send) = queue.get() { return Ok(send.clone()); }
    let (send, receive) = bounded::<Job>(64);
    launch(receive.clone())?;
    for _ in 1..4 {
        if launch(receive.clone()).is_err() { break; }
    }
    Ok(queue.get_or_init(|| send).clone())
}

fn launch(jobs: crossbeam_channel::Receiver<Job>) -> io::Result<()> {
    thread::Builder::new().name("net-connect".into()).spawn(move || {
        while let Ok(job) = jobs.recv() { job(); }
    }).map(|_| ())
}

fn workers() -> io::Result<Sender<Job>> {
    static QUEUE: OnceLock<Sender<Job>> = OnceLock::new();
    pool(&QUEUE, launch)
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

    fn subscribe(&self) -> io::Result<crossbeam_channel::Receiver<()>> {
        let (wake, cancel) = bounded(1);
        self.wake.set(wake).map_err(|_| io::Error::other("connection already started"))?;
        Ok(cancel)
    }

    fn remaining(&self, deadline: Instant) -> io::Result<Duration> {
        if self.closed.load(std::sync::atomic::Ordering::SeqCst) { return Err(ErrorKind::Interrupted.into()); }
        deadline.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()).ok_or_else(|| ErrorKind::TimedOut.into())
    }
}

pub(super) fn connect(host: String, port: u16, stop: Arc<Cancel>, timeout: Duration) -> io::Result<TcpStream> {
    if let Ok(ip) = host.parse() {
        let deadline = Instant::now() + timeout;
        let cancel = stop.subscribe()?;
        return submit(workers()?, &stop, &cancel, deadline, move |worker| {
            TcpStream::connect_timeout(&SocketAddr::new(ip, port), worker.remaining(deadline)?)
        });
    }
    dial(stop, timeout, move || (host, port).to_socket_addrs(), TcpStream::connect_timeout)
}

fn try_addresses(stop: &Cancel, addresses: &[SocketAddr], remaining: impl Fn() -> io::Result<Duration>, mut attempt: impl FnMut(&SocketAddr, Duration) -> io::Result<TcpStream>) -> io::Result<TcpStream> {
    let mut last = io::Error::new(ErrorKind::NotFound, "the host name did not resolve");
    for (index, target) in addresses.iter().enumerate() {
        if stop.closed.load(std::sync::atomic::Ordering::SeqCst) { return Err(ErrorKind::Interrupted.into()); }
        let count = u32::try_from(addresses.len() - index).unwrap_or(u32::MAX);
        let timeout = (remaining()? / count).max(Duration::from_nanos(1));
        match attempt(target, timeout) {
            Ok(stream) => return Ok(stream),
            Err(error) => last = error,
        }
    }
    Err(last)
}

fn dial<I: Iterator<Item = SocketAddr>>(stop: Arc<Cancel>, timeout: Duration,
    resolve: impl FnOnce() -> io::Result<I> + Send + 'static,
    attempt: impl FnMut(&SocketAddr, Duration) -> io::Result<TcpStream> + Send + 'static,
) -> io::Result<TcpStream> {
    static DNS: OnceLock<Sender<Job>> = OnceLock::new();
    let deadline = Instant::now() + timeout;
    let cancel = stop.subscribe()?;
    let addresses: Vec<_> = submit(pool(&DNS, launch)?, &stop, &cancel, deadline, move |_| Ok(resolve()?.collect()))?;
    submit(workers()?, &stop, &cancel, deadline, move |worker| {
        try_addresses(worker, &addresses, || worker.remaining(deadline), attempt)
    })
}

fn submit<T: Send + 'static>(queue: Sender<Job>, stop: &Arc<Cancel>, cancel: &crossbeam_channel::Receiver<()>, deadline: Instant,
    work: impl FnOnce(&Cancel) -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    stop.remaining(deadline)?;
    let (send, receive) = bounded(1);
    let worker = stop.clone();
    let job: Job = Box::new(move || {
        let result = worker.remaining(deadline).and_then(|_| work(&worker));
        let _ = send.send(result);
    });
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
