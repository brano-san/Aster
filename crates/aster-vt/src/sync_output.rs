use crate::{FairMutex, Terminal};
use std::sync::{Arc, Weak, atomic::{AtomicBool, Ordering}};
use std::time::Instant;

struct Job {
    timer: SyncDeadline,
    wake: Box<dyn Fn() + Send>,
}

fn run(rx: std::sync::mpsc::Receiver<Job>) {
    let mut pending = Vec::<Job>::new();
    loop {
        let now = Instant::now();
        pending.retain_mut(|job| job.timer.service(Some(now), &job.wake));
        if let Some(at) = pending.iter().map(|job| job.timer.at).min() {
            match rx.recv_timeout(at.saturating_duration_since(Instant::now())) {
                Ok(job) => pending.push(job),
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            }
        } else if let Ok(job) = rx.recv() {
            pending.push(job);
        } else { return; }
    }
}

pub struct SyncDeadline {
    terminal: Weak<FairMutex<Terminal>>,
    owner: Weak<AtomicBool>,
    at: Instant,
}

impl SyncDeadline {
    pub fn schedule(self, wake: impl Fn() + Send + 'static) {
        use std::sync::{OnceLock, mpsc};
        static TIMER: OnceLock<mpsc::Sender<Job>> = OnceLock::new();
        let tx = TIMER.get_or_init(|| {
            let (tx, rx) = mpsc::channel();
            let _ = std::thread::Builder::new().name("aster-vt-sync".into()).spawn(move || run(rx));
            tx
        });
        if let Err(mpsc::SendError(mut job)) = tx.send(Job { timer: self, wake: Box::new(wake) }) {
            job.timer.service(None, job.wake);
        }
    }

    pub fn at(&self) -> Instant { self.at }

    pub fn service(&mut self, now: Option<Instant>, wake: impl FnOnce()) -> bool {
        if now.is_some_and(|now| now < self.at) { return true; }
        let Some(shared) = self.terminal.upgrade() else { return false };
        let mut changed = false;
        let pending = Terminal::with_archive_batch(&shared, |t| {
            if self.owner.as_ptr() != Arc::as_ptr(&t.listener.replaying) { return false; }
            if let Some(at) = t.sync_deadline() {
                if now.is_some_and(|now| now < at) {
                    self.at = at;
                    return true;
                }
                changed = t.finish_sync();
            }
            t.sync_watched = false;
            false
        });
        if changed { wake(); }
        pending
    }
}

const SYNC_LIMIT: usize = 2 * 1024 * 1024;
const BEGIN: &[u8] = b"\x1b[?2026h";
const END: &[u8] = b"\x1b[?2026l";

#[derive(Default)]
pub(crate) struct Batch {
    text: Vec<u8>,
    images: Vec<(usize, crate::graphics::Command)>,
    image_bytes: usize,
    pub(crate) pending_file_policy: bool,
    renewed: Option<Instant>,
    saved: bool,
    sniffer: crate::osc::Sniffer,
    work: usize,
}

impl Batch {
    pub(crate) fn discard_images(&mut self) {
        self.images = Vec::new();
        self.image_bytes = 0;
    }

}

impl Terminal {
    pub(crate) fn ordered_image(&mut self, command: crate::graphics::Command, saved: bool, seq: u64) {
        if self.sync_deadline().is_some() {
            let bytes = self.batch.image_bytes + command.usage();
            if self.batch.images.len() < 1024 && bytes + self.image_memory() <= self.graphics.cap
                && self.batch.text.len() + self.parser.sync_bytes_count() + bytes < SYNC_LIMIT - 1 {
                self.batch.image_bytes = bytes;
                self.batch.saved = saved;
                self.batch.images.push((self.batch.text.len(), command));
                return;
            }
            self.publish_batch(saved, seq);
        }
        command.apply(self, seq);
    }

    pub(crate) fn ordered_text(&mut self, bytes: &[u8], saved: bool, seq: u64, private: bool) {
        if self.batch.images.is_empty() && self.batch.text.is_empty() && (!bytes.starts_with(b"]133;") || self.sync_deadline().is_none()) {
            self.dispatch_text(bytes, saved, seq, private);
            return self.settle_upload();
        }
        let clusters = self.clusters.enabled();
        let Batch { sniffer, work, .. } = &mut self.batch;
        sniffer.scan(bytes, |_, sequence| *work = work.saturating_add(sequence.held_work(self.size, clusters)));
        *work = work.saturating_add(crate::osc::text_work(bytes, self.size, self.term.mode().contains(crate::TermMode::INSERT)));
        if private || self.sync_work + self.batch.work >= crate::osc::WORK_BATCH || self.batch.image_bytes + self.batch.text.len() + self.parser.sync_bytes_count() + bytes.len() >= SYNC_LIMIT - 1 {
            self.publish_batch(saved, seq);
            return self.dispatch_text(bytes, saved, seq, private);
        }
        let batch = &mut self.batch;
        batch.pending_file_policy |= bytes.starts_with(b"]133;") || bytes.starts_with(b"]7;") || bytes.starts_with(b"]9;9;") || bytes.starts_with(b"]1337;CurrentDir=");
        batch.saved = saved;
        let old = batch.text.len();
        let from = old.saturating_sub(END.len() - 1).max(batch.images.last().map_or(0, |item| item.0));
        batch.text.extend_from_slice(bytes);
        for (i, code) in batch.text[from..].windows(END.len()).enumerate() {
            if code == BEGIN {
                batch.renewed = Some(Instant::now() + std::time::Duration::from_millis(150));
            } else if code == END {
                let end = from + i + END.len();
                batch.text.truncate(end);
                self.publish_batch(saved, seq);
                if end - old < bytes.len() { self.dispatch_text(&bytes[end - old..], saved, seq, private); }
                break;
            }
        }
    }

    pub(crate) fn publish_batch(&mut self, saved: bool, seq: u64) {
        let batch = std::mem::take(&mut self.batch);
        self.dispatch_text(&[], saved, seq, false);
        let mut start = 0;
        for (at, command) in batch.images {
            self.publish_text(&batch.text[start..at], batch.saved, seq);
            command.apply(self, seq);
            start = at;
        }
        self.publish_text(&batch.text[start..], batch.saved, seq);
        self.settle_upload();
    }

    fn settle_upload(&mut self) {
        if self.graphics.begun_after_held_text && self.sync_deadline().is_none() { self.graphics.begun_after_held_text = false; }
    }

    fn publish_text(&mut self, bytes: &[u8], saved: bool, seq: u64) {
        if !bytes.is_empty() {
            self.dispatch_text(bytes, saved, seq, false);
            if self.sync_deadline().is_some() { self.dispatch_text(&[], saved, seq, false); }
        }
    }

    pub(crate) fn sync_deadline(&self) -> Option<Instant> {
        self.batch.renewed.or_else(|| self.parser.sync_timeout().sync_timeout())
    }

    pub fn feed_live(shared: &Arc<FairMutex<Self>>, bytes: &[u8], diagnostic: impl FnMut(&[u8],Vec<u8>)) -> Option<SyncDeadline> {
        if !Self::feed_shared_pending(shared, bytes, diagnostic) { return None; }
        let mut t = shared.lock();
        let at = t.sync_deadline()?;
        if std::mem::replace(&mut t.sync_watched, true) { return None; }
        Some(SyncDeadline { terminal: Arc::downgrade(shared), owner: Arc::downgrade(&t.listener.replaying), at })
    }

    pub fn finish_sync(&mut self) -> bool {
        if self.sync_deadline().is_none() { return false; }
        if let Some(recording) = &mut self.recording { recording.push(crate::fixture::Step::FinishSync); }
        self.search_candidates = None;
        if let Some(search) = &mut self.search { search.dirty = true; }
        let replay = self.graphics_stream.replaying;
        let previous = self.listener.replaying.swap(replay, Ordering::Relaxed);
        let output_seq = self.output_seq.wrapping_add(1);
        self.publish_batch(replay, output_seq);
        self.output_seq = output_seq;
        self.publications = self.publications.wrapping_add(1);
        self.listener.replaying.store(previous, Ordering::Relaxed);
        self.finish_observation();
        self.bump();
        if let Some(keep) = self.pending_clear.take() { self.clear_grid(keep); }
        true
    }
}

#[cfg(test)]
#[path = "../test/sync_output.rs"]
mod tests;
