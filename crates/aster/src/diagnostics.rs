use crossbeam_channel::{bounded, Sender};
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::{Arc, atomic::{AtomicU64, Ordering}};
use std::time::{Duration, Instant};

const CAPACITY: usize = 256;
const MAX_RECORD: usize = 64 * 1024;
const DRAIN_LIMIT: Duration = Duration::from_millis(250);

enum Message {
    Record(Vec<u8>),
    Finish(Sender<()>),
}

#[derive(Clone)]
pub struct Writer {
    tx: Sender<Message>,
    dropped: Arc<AtomicU64>,
}

impl Write for Writer {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if buf.len() > MAX_RECORD || self.tx.is_full() || self.tx.try_send(Message::Record(buf.to_vec())).is_err() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}

pub struct Guard(Writer);

impl Guard {
    pub fn finish(self, result: Result<(), aster_platform::PlatformError>) -> Result<(), aster_platform::PlatformError> {
        if let Err(e) = &result { tracing::error!("{} (0x{:08X})", e.localized(), e.code as u32); }
        result
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let start = Instant::now();
        let (done, wait) = bounded(1);
        if self.0.tx.send_timeout(Message::Finish(done), DRAIN_LIMIT).is_ok() {
            let _ = wait.recv_timeout(DRAIN_LIMIT.saturating_sub(start.elapsed()));
        }
    }
}

pub fn start(path: Option<PathBuf>) -> io::Result<(Writer, Guard)> {
    spawn(move || crate::log::open(path.as_deref()))
}

fn spawn<W: Write>(open: impl FnOnce() -> W + Send + 'static) -> io::Result<(Writer, Guard)> {
    let (tx, rx) = bounded(CAPACITY);
    let writer = Writer { tx, dropped: Arc::default() };
    let dropped = writer.dropped.clone();
    std::thread::Builder::new().name("aster-diagnostics".into()).spawn(move || {
        let mut sink = open();
        let mut failed = false;
        for message in rx {
            let skipped = dropped.swap(0, Ordering::Relaxed);
            if skipped != 0 { let _ = writeln!(sink, "Dropped {skipped} diagnostic records"); }
            match message {
                Message::Record(bytes) => {
                    if let Err(error) = sink.write_all(&bytes) {
                        if !failed { let _ = writeln!(io::stderr(), "Diagnostic write failed: {error}"); }
                        failed = true;
                    } else { failed = false; }
                }
                Message::Finish(done) => {
                    if let Err(error) = sink.flush() { let _ = writeln!(io::stderr(), "Diagnostic flush failed: {error}"); }
                    let _ = done.send(());
                    break;
                }
            }
        }
    })?;
    Ok((writer.clone(), Guard(writer)))
}

#[cfg(test)]
#[path = "../test/diagnostics.rs"]
mod tests;
