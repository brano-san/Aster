use super::{Note, Outcome};
use aster_proto::transfer_write::{Completion, Receipt, Transfer, WriteWindow};
use crossbeam_channel::{bounded, Receiver, Sender};
use std::collections::VecDeque;
use std::io::ErrorKind;
use std::time::{Duration, Instant};

const WRITE_IDLE: Duration = Duration::from_secs(120);

#[derive(Default)]
pub struct Writes {
    id: u64,
    current: Option<Transfer>,
    pending: VecDeque<Vec<u8>>,
    queued: Option<Sender<()>>,
    next_note: Option<Note>,
    outstanding: VecDeque<u64>,
    last: Option<(u64, Instant)>,
    deadline: Option<Instant>,
}

impl Writes {
    pub fn start(&mut self) {
        self.id = self.id.wrapping_add(1);
        self.current = Some(Transfer::new(self.id));
        self.last = None;
        self.outstanding.clear();
        self.deadline = None;
    }

    pub fn cancel(&mut self) -> Option<Note> {
        if let Some(token) = self.current.take() { token.cancel(); }
        self.pending.clear();
        self.queued = None;
        self.outstanding.clear();
        self.deadline = None;
        self.next_note.take()
    }

    pub fn deadline(&self) -> Option<Instant> { self.deadline }

    pub fn stage(&mut self, out: &mut Outcome, reader: bool) -> Option<Receiver<()>> {
        if out.write.is_empty() || self.current.is_none() { return None; }
        if out.note.is_some_and(|note| note != Note::Running) { self.next_note = out.note.take(); }
        self.pending.extend(out.write.drain(..));
        self.deadline.get_or_insert_with(|| Instant::now() + WRITE_IDLE);
        if !reader { return None; }
        let (queued, wait) = bounded(0);
        self.queued = Some(queued);
        Some(wait)
    }

    pub fn pending(&self) -> bool { !self.pending.is_empty() }

    pub fn reserve(&mut self, window: &mut WriteWindow) -> Result<(Vec<u8>, Receipt), ErrorKind> {
        let bytes = self.pending.front().unwrap();
        let token = self.current.as_ref().ok_or(ErrorKind::Interrupted)?;
        let receipt = window.try_reserve(token, bytes.len())?;
        self.outstanding.push_back(receipt.sequence());
        let bytes = self.pending.pop_front().unwrap();
        Ok((bytes, receipt))
    }

    pub fn submitted(&mut self) -> Option<Note> {
        if !self.pending.is_empty() { return None; }
        self.queued = None;
        self.next_note.take()
    }

    pub fn complete(&mut self, completion: Completion) -> Result<Option<Instant>, ErrorKind> {
        if completion.id != self.id { return Ok(None); }
        let Some(index) = self.outstanding.iter().position(|&n| n == completion.sequence) else { return Ok(None) };
        self.outstanding.remove(index);
        let when = completion.outcome?;
        if self.last.is_none_or(|(sequence, _)| completion.sequence > sequence) {
            self.last = Some((completion.sequence, when));
        }
        if self.outstanding.is_empty() && self.pending.is_empty() {
            self.deadline = None;
            Ok(self.last.map(|(_, when)| when))
        } else {
            self.deadline = Some(when + WRITE_IDLE);
            Ok(None)
        }
    }
}

#[cfg(test)]
#[path = "../test/transfer_queue.rs"]
mod tests;
