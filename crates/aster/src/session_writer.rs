use aster_core::app::Shared;
use aster_platform::ProtectedWriter;
use crate::environment_set::Prepared;
use crossbeam_channel::{bounded, Receiver, Sender};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant};
use std::io::{self, Write};

pub enum Out {
    Paste(aster_core::paste_stream::PasteJob),
    Protected(Vec<u8>),
    Keys(Vec<u8>),
    Abort(Vec<u8>),
    Block(Vec<u8>, aster_proto::transfer_write::Receipt),
    SerialControl(Sender<aster_serial::session::Input>, aster_serial::session::Input),
    Environment(Prepared, Box<dyn FnOnce() + Send>),
}

const IDLE: u8 = 0;
const WAITING: u8 = 1;
const CANCELLED: u8 = 2;
const CLOSED: u8 = 3;

pub struct Prompts {
    state: AtomicU8,
    wake: Sender<()>,
    changed: Receiver<()>,
}

impl Prompts {
    pub fn new() -> Arc<Self> {
        let (wake, changed) = bounded(1);
        Arc::new(Self { state: AtomicU8::new(IDLE), wake, changed })
    }

    pub fn reserve(&self) -> bool {
        if self.state.compare_exchange(IDLE, WAITING, Ordering::AcqRel, Ordering::Acquire).is_ok() { return true; }
        self.cancel();
        false
    }

    pub fn cancel(&self) -> bool {
        if self.state.load(Ordering::Acquire) == IDLE { return false; }
        if self.state.compare_exchange(WAITING, CANCELLED, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            let _ = self.wake.try_send(());
        }
        true
    }

    pub fn close(&self) {
        self.state.store(CLOSED, Ordering::Release);
        let _ = self.wake.try_send(());
    }

    fn release(&self) {
        let mut state = self.state.load(Ordering::Acquire);
        while state != CLOSED {
            match self.state.compare_exchange_weak(state, IDLE, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => break,
                Err(actual) => state = actual,
            }
        }
    }

    fn waiting(&self) -> bool { self.state.load(Ordering::Acquire) == WAITING }

    pub fn output(&self) {
        if self.waiting() { let _ = self.wake.try_send(()); }
    }

    fn matches(terminal: &aster_vt::Terminal, marker: &str) -> bool {
        let (line, _) = terminal.prompt_line();
        let line = line.trim();
        line.strip_suffix(':').unwrap_or(line) == marker
    }

    fn confirm(&self, terminal: &Shared, marker: &str, bytes: &[u8], deadline: Instant, now: impl Fn() -> Instant) -> bool {
        while self.waiting() && now() < deadline {
            if self.changed.recv_deadline(deadline).is_err() { break; }
            let mut terminal = terminal.lock();
            if !Self::matches(&terminal, marker) { continue; }
            if now() >= deadline || !self.waiting() { return false; }
            terminal.protect_input(bytes);
            return true;
        }
        false
    }
}

fn compact(bytes: &Vec<u8>) -> bool {
    !bytes.is_empty() && bytes.capacity() <= bytes.len().saturating_mul(2).max(64)
}

pub struct Writer {
    pub prompts: Arc<Prompts>,
    pub writer: Box<dyn Write + Send>,
    pub raw: Option<Box<dyn Write + Send>>,
    pub keys: Option<aster_platform::KeySender>,
    pub transfer: Option<aster_platform::TransferWriter>,
    pub protected: Option<ProtectedWriter>,
    pub terminal: Shared,
}

impl Writer {
    pub fn run(&mut self, input: Receiver<Out>, batch_keys: bool) -> io::Result<()> {
        let mut pending = None;
        let mut batch = [0u8; 4096];
        while let Some(out) = pending.take().or_else(|| input.recv().ok()) {
            match out {
                Out::Protected(bytes) => {
                    self.terminal.lock().protect_input(&bytes);
                    self.write_protected(bytes)?;
                }
                Out::Environment(env, failed) => {
                    let result = self.environment(env);
                    self.prompts.release();
                    if !result? { failed(); }
                }
                Out::Paste(job) => job.send(&mut self.writer)?,
                Out::Keys(bytes) => {
                    let mut count = 0;
                    if batch_keys && bytes.len() < batch.len() {
                        let mut len = bytes.len();
                        for next in input.try_iter().take(input.len().min(batch.len())) {
                            match next {
                                Out::Keys(more) if more.len() <= batch.len() - len => {
                                    if count == 0 { batch[..len].copy_from_slice(&bytes); }
                                    batch[len..len + more.len()].copy_from_slice(&more);
                                    len += more.len();
                                    count = len;
                                }
                                other => { pending = Some(other); break; }
                            }
                            if len == batch.len() { break; }
                        }
                    }
                    if let Some(send) = self.keys.as_ref().filter(|_| count == 0 && compact(&bytes)) {
                        send(bytes)?;
                    } else {
                        write(&mut self.writer, if count == 0 { &bytes } else { &batch[..count] })?;
                    }
                }
                Out::Block(bytes, receipt) => {
                    if receipt.cancelled() {
                        receipt.complete(Err(io::ErrorKind::Interrupted));
                    } else if let Some(send) = &self.transfer {
                        send(bytes, receipt)?;
                    } else {
                        let result = write(self.raw.as_mut().unwrap_or(&mut self.writer), &bytes);
                        receipt.complete(result.as_ref().map(|_| ()).map_err(io::Error::kind));
                        result?;
                    }
                }
                Out::Abort(bytes) => write(self.raw.as_mut().unwrap_or(&mut self.writer), &bytes)?,
                Out::SerialControl(input, message) => input.send(message).map_err(|_| io::ErrorKind::BrokenPipe)?,
            }
        }
        Ok(())
    }

    fn environment(&mut self, env: Prepared) -> io::Result<bool> {
        let mut reads = env.reads.into_iter().peekable();
        if reads.peek().is_some_and(|(marker, _)| Prompts::matches(&self.terminal.lock(), marker)) { return Ok(false); }
        let _ = self.prompts.changed.try_recv();
        if !self.prompts.waiting() { return Ok(false); }
        write(&mut self.writer, env.command.as_bytes())?;
        for (marker, value) in reads {
            let mut bytes = value.into_bytes();
            bytes.push(b'\r');
            if !self.prompts.confirm(&self.terminal, &marker, &bytes, Instant::now() + Duration::from_secs(10), Instant::now) { return Ok(false); }
            self.write_protected(bytes)?;
        }
        Ok(true)
    }

    fn write_protected(&mut self, bytes: Vec<u8>) -> io::Result<()> {
        match &self.protected {
            Some(send) => send(bytes),
            None => write(&mut self.writer, &bytes),
        }
    }
}

fn write(writer: &mut dyn Write, bytes: &[u8]) -> io::Result<()> {
    writer.write_all(bytes)?;
    writer.flush()
}

#[cfg(test)]
pub(crate) use tests::allocations;

#[cfg(test)]
#[path = "../test/session_writer.rs"]
mod tests;
