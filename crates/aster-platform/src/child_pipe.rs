use std::io::{self, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

type Interrupt = Box<dyn Fn(&JoinHandle<()>) + Send>;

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

impl Pipe {
    pub fn spawn(self, run: impl FnOnce(&mut dyn Read) + Send + 'static) -> io::Result<Worker> {
        let stop = Arc::new(AtomicBool::new(false));
        let mut reader = Cancellable { reader: self.input, stop: stop.clone() };
        let (finished, done) = mpsc::channel::<()>();
        let thread = thread::Builder::new().name("aster-child-output".into()).spawn(move || {
            let _finished = finished;
            run(&mut reader);
        })?;
        Ok(Worker { stop, interrupt: self.interrupt, thread: Some(thread), done })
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
