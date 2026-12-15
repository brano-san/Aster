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

    pub fn block(&self) -> (Receipt, mpsc::Receiver<Outcome>) {
        let (send, receive) = mpsc::channel();
        (Receipt(Arc::new(Pending { transfer: self.clone(), send })), receive)
    }
}

#[derive(Debug)]
struct Pending {
    transfer: Transfer,
    send: mpsc::Sender<Outcome>,
}

#[derive(Clone, Debug)]
pub struct Receipt(Arc<Pending>);

impl PartialEq for Receipt {
    fn eq(&self, other: &Self) -> bool { Arc::ptr_eq(&self.0, &other.0) }
}

impl Eq for Receipt {}

impl Receipt {
    pub fn id(&self) -> u64 { self.0.transfer.id }

    pub fn cancelled(&self) -> bool {
        self.0.transfer.cancelled.load(Ordering::Acquire)
    }

    pub fn complete(self, result: Result<(), ErrorKind>) {
        let _ = self.0.send.send(result.map(|()| Instant::now()));
    }
}

#[cfg(test)]
#[path = "../test/transfer_write.rs"]
mod tests;
