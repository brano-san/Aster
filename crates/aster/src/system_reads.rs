use crate::secrets::{Reply, SystemStore};
use crossbeam_channel::{bounded, Sender};
use std::sync::{Arc, Weak, atomic::{AtomicBool, Ordering}};
use std::time::{Duration, Instant};

pub fn deadline() -> Instant { Instant::now() + Duration::from_secs(30) }

struct Ticket {
    key: String,
    cancelled: AtomicBool,
}

struct Job {
    ticket: Arc<Ticket>,
    until: Instant,
    reply: Reply<Option<String>>,
}

#[derive(Default)]
pub struct Reads {
    tx: Option<Sender<Job>>,
    pending: Vec<Weak<Ticket>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Reads {
    pub fn cancel(&mut self, key: Option<&str>) {
        self.pending.retain(|pending| {
            let Some(ticket) = pending.upgrade() else { return false };
            if key.is_some_and(|s| s != ticket.key) { return true; }
            ticket.cancelled.store(true, Ordering::Release);
            false
        });
    }

    pub fn submit(&mut self, store: &Arc<dyn SystemStore>, key: String, until: Instant, reply: Reply<Option<String>>) {
        if Instant::now() >= until { return reply(None); }
        if self.tx.is_none() {
            let (tx, rx) = bounded::<Job>(64);
            let store = store.clone();
            match std::thread::Builder::new().name("aster-system-read".into()).spawn(move || {
                for job in rx {
                    let active = || !job.ticket.cancelled.load(Ordering::Acquire) && Instant::now() < job.until;
                    let result = if active() { store.get_while(&job.ticket.key, &active) } else { None };
                    (job.reply)(result.filter(|_| active()));
                }
            }) {
                Ok(thread) => {
                    self.tx = Some(tx);
                    self.worker = Some(thread);
                }
                Err(error) => {
                    tracing::warn!(%error, "system store reader");
                    return reply(None);
                }
            }
        }
        let ticket = Arc::new(Ticket { key, cancelled: AtomicBool::new(false) });
        self.pending.retain(|pending| pending.strong_count() != 0);
        self.pending.push(Arc::downgrade(&ticket));
        if let Err(error) = self.tx.as_ref().unwrap().try_send(Job { ticket, until, reply }) {
            (error.into_inner().reply)(None);
        }
    }
}

impl Drop for Reads {
    fn drop(&mut self) {
        self.cancel(None);
        self.tx.take();
        if let Some(worker) = self.worker.take() { let _ = worker.join(); }
    }
}
