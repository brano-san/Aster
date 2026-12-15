use std::io::ErrorKind;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Instant;

#[derive(Clone, Debug)]
pub struct Transfer {
    pub id: u64,
    cancelled: Arc<AtomicBool>,
}

pub type Outcome = Result<Instant, ErrorKind>;

impl Transfer {
    pub fn new(id: u64) -> Self {
        Self { id, cancelled: Arc::default() }
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

pub const MAX_BLOCKS: usize = 8;
pub const MAX_BYTES: usize = 128 * 1024;

#[derive(Debug)]
pub struct Completion {
    pub id: u64,
    pub sequence: u64,
    pub outcome: Outcome,
    bytes: usize,
}

pub struct WriteWindow {
    send: mpsc::SyncSender<Completion>,
    receive: mpsc::Receiver<Completion>,
    sequence: u64,
    bytes: usize,
    blocks: usize,
}

impl Default for WriteWindow {
    fn default() -> Self {
        let (send, receive) = mpsc::sync_channel(MAX_BLOCKS);
        Self { send, receive, sequence: 0, bytes: 0, blocks: 0 }
    }
}

impl WriteWindow {
    pub fn try_reserve(&mut self, transfer: &Transfer, bytes: usize) -> Result<Receipt, ErrorKind> {
        if transfer.cancelled.load(Ordering::Acquire) { return Err(ErrorKind::Interrupted); }
        if bytes > MAX_BYTES { return Err(ErrorKind::InvalidInput); }
        if self.blocks == MAX_BLOCKS || bytes > MAX_BYTES - self.bytes { return Err(ErrorKind::WouldBlock); }
        self.blocks += 1;
        self.bytes += bytes;
        self.sequence = self.sequence.wrapping_add(1);
        Ok(Receipt(Arc::new(Pending {
            transfer: transfer.clone(), sequence: self.sequence, bytes, send: self.send.clone(), finished: AtomicBool::new(false),
        })))
    }

    fn release(&mut self, result: Completion) -> Completion {
        self.blocks -= 1;
        self.bytes -= result.bytes;
        result
    }

    pub fn try_recv(&mut self) -> Result<Completion, mpsc::TryRecvError> {
        self.receive.try_recv().map(|result| self.release(result))
    }

    pub fn recv_timeout(&mut self, timeout: std::time::Duration) -> Result<Completion, mpsc::RecvTimeoutError> {
        self.receive.recv_timeout(timeout).map(|result| self.release(result))
    }
}

#[derive(Debug)]
struct Pending {
    transfer: Transfer,
    sequence: u64,
    bytes: usize,
    send: mpsc::SyncSender<Completion>,
    finished: AtomicBool,
}

impl Pending {
    fn finish(&self, outcome: Outcome) {
        if self.finished.swap(true, Ordering::AcqRel) { return; }
        let _ = self.send.try_send(Completion { id: self.transfer.id, sequence: self.sequence, outcome, bytes: self.bytes });
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if !*self.finished.get_mut() { self.finish(Err(ErrorKind::BrokenPipe)); }
    }
}

#[derive(Clone, Debug)]
pub struct Receipt(Arc<Pending>);

impl PartialEq for Receipt {
    fn eq(&self, other: &Self) -> bool { Arc::ptr_eq(&self.0, &other.0) }
}

impl Eq for Receipt {}

impl Receipt {
    pub fn sequence(&self) -> u64 { self.0.sequence }

    pub fn id(&self) -> u64 { self.0.transfer.id }

    pub fn cancelled(&self) -> bool {
        self.0.transfer.cancelled.load(Ordering::Acquire)
    }

    pub fn complete(self, result: Result<(), ErrorKind>) {
        self.0.finish(result.map(|()| Instant::now()));
    }
}

#[cfg(test)]
#[path = "../test/transfer_write.rs"]
mod tests;
