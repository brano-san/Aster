use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

type Interrupt = Box<dyn Fn(&JoinHandle<()>) + Send>;

pub struct Task {
    pub child: std::process::Child,
    pub stop_tree: Box<dyn FnOnce()>,
}

pub struct Pipe {
    pub input: Box<dyn Read + Send>,
    pub interrupt: Interrupt,
}

struct Cancellable {
    reader: Box<dyn Read + Send>,
    stop: Arc<AtomicBool>,
}

impl Read for Cancellable {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.stop.load(Ordering::Acquire) { return Ok(0); }
        self.reader.read(buf)
    }
}

pub struct Worker {
    stop: Arc<AtomicBool>,
    interrupt: Interrupt,
    thread: Option<JoinHandle<()>>,
    done: mpsc::Receiver<()>,
}

pub struct Sink {
    pub output: Box<dyn io::Write + Send>,
    pub interrupt: Interrupt,
}

struct CancellableWriter {
    writer: Box<dyn io::Write + Send>,
    stop: Arc<AtomicBool>,
}

impl io::Write for CancellableWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.stop.load(Ordering::Acquire) { return Err(io::ErrorKind::BrokenPipe.into()); }
        self.writer.write(data)
    }

    fn flush(&mut self) -> io::Result<()> { self.writer.flush() }
}

impl Worker {
    fn spawn(name: &str, interrupt: Interrupt, run: impl FnOnce(Arc<AtomicBool>) + Send + 'static) -> io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = stop.clone();
        let (finished, done) = mpsc::channel::<()>();
        let thread = thread::Builder::new().name(name.into()).spawn(move || {
            let _finished = finished;
            run(cancelled);
        })?;
        Ok(Self { stop, interrupt, thread: Some(thread), done })
    }
}

impl Pipe {
    pub fn spawn(self, run: impl FnOnce(&mut dyn Read) + Send + 'static) -> io::Result<Worker> {
        Worker::spawn("aster-child-output", self.interrupt, move |stop| run(&mut Cancellable { reader: self.input, stop }))
    }
}

impl Sink {
    pub fn spawn(self, run: impl FnOnce(&mut dyn io::Write) + Send + 'static) -> io::Result<Worker> {
        Worker::spawn("aster-child-input", self.interrupt, move |stop| run(&mut CancellableWriter { writer: self.output, stop }))
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let Some(thread) = self.thread.take() else { return };
        if let Err(mpsc::RecvTimeoutError::Timeout) = self.done.recv_timeout(Duration::from_millis(50)) {
            self.stop.store(true, Ordering::Release);
            loop {
                (self.interrupt)(&thread);
                if self.done.recv_timeout(Duration::from_millis(5)) != Err(mpsc::RecvTimeoutError::Timeout) { break; }
            }
        }
        let _ = thread.join();
    }
}
