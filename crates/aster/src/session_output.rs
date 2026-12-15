use crossbeam_channel::{Receiver, Sender};
use std::io::{self, Read};

pub(crate) struct Output {
    rx: Receiver<Vec<u8>>,
    cursor: aster_platform::chunk_reader::Cursor,
    drained: Option<Sender<()>>,
}

impl Output {
    pub(crate) fn new(rx: Receiver<Vec<u8>>, drained: Option<Sender<()>>) -> Self {
        Self { rx, cursor: Default::default(), drained }
    }
}

impl Read for Output {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let n = self.cursor.read(out, || self.rx.recv().ok());
        if n == 0 && !out.is_empty() { self.drained = None; }
        Ok(n)
    }
}

pub const DISPLAY_LIMIT: usize = 4 * 1024 * 1024;

#[derive(Default)]
struct Pending {
    bytes: std::collections::VecDeque<u8>,
    issued: u64,
    turn: u64,
    finished: bool,
    stopping: bool,
    aborted: bool,
}

#[derive(Default)]
pub struct Display {
    state: std::sync::Mutex<Pending>,
    readable: std::sync::Condvar,
    writable: std::sync::Condvar,
}

impl Display {
    pub fn stage(&self, bytes: Vec<u8>) -> impl FnOnce() -> bool + '_ {
        let ticket = {
            let mut state = self.state.lock().unwrap();
            if state.finished || state.aborted { None } else {
                let ticket = state.issued;
                state.issued = ticket.wrapping_add(1);
                Some(ticket)
            }
        };
        move || ticket.is_some_and(|ticket| self.publish(ticket, &bytes))
    }

    fn publish(&self, ticket: u64, mut bytes: &[u8]) -> bool {
        let mut state = self.state.lock().unwrap();
        loop {
            if state.aborted { return false; }
            if state.turn != ticket || state.bytes.len() == DISPLAY_LIMIT {
                if state.stopping {
                    state.aborted = true;
                    self.writable.notify_all();
                    self.readable.notify_one();
                    return false;
                }
                state = self.writable.wait(state).unwrap();
                continue;
            }
            let n = bytes.len().min(DISPLAY_LIMIT - state.bytes.len());
            state.bytes.extend(&bytes[..n]);
            self.readable.notify_one();
            bytes = &bytes[n..];
            if bytes.is_empty() {
                state.turn = ticket.wrapping_add(1);
                self.writable.notify_all();
                return true;
            }
        }
    }

    pub fn try_append(&self, bytes: &[u8]) -> io::Result<()> {
        let mut state = self.state.lock().unwrap();
        if state.aborted || state.finished { return Err(io::ErrorKind::BrokenPipe.into()); }
        if state.turn != state.issued || bytes.len() > DISPLAY_LIMIT - state.bytes.len() {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        state.bytes.extend(bytes);
        self.readable.notify_one();
        Ok(())
    }

    pub fn finish(&self) {
        self.state.lock().unwrap().finished = true;
        self.readable.notify_one();
    }

    pub fn abort(&self) {
        self.state.lock().unwrap().aborted = true;
        self.writable.notify_all();
        self.readable.notify_one();
    }

    pub fn stop(&self) {
        self.state.lock().unwrap().stopping = true;
        self.writable.notify_all();
    }

    pub fn reader(self: &std::sync::Arc<Self>, drained: Sender<()>) -> impl Read + Send + 'static {
        Shown { display: self.clone(), drained: Some(drained) }
    }

    #[cfg(test)]
    pub fn wait_full(&self) -> usize {
        let (state, _) = self.readable.wait_timeout_while(self.state.lock().unwrap(), std::time::Duration::from_secs(30),
            |state| state.bytes.len() < DISPLAY_LIMIT && !(state.aborted || state.finished && state.turn == state.issued)).unwrap();
        state.bytes.len()
    }
}

struct Shown {
    display: std::sync::Arc<Display>,
    drained: Option<Sender<()>>,
}

impl Read for Shown {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.drained.is_none() || out.is_empty() { return Ok(0); }
        let state = self.display.state.lock().unwrap();
        let mut state = self.display.readable.wait_while(state, |s| s.bytes.is_empty() && !(s.aborted || s.finished && s.turn == s.issued)).unwrap();
        let n = state.bytes.read(out)?;
        if n == 0 { self.drained = None; }
        let large = (state.bytes.is_empty() && state.bytes.capacity() > 128 * 1024).then(|| std::mem::take(&mut state.bytes));
        drop(state);
        self.display.writable.notify_all();
        drop(large);
        Ok(n)
    }
}

impl Drop for Shown {
    fn drop(&mut self) {
        let mut state = self.display.state.lock().unwrap();
        state.aborted = true;
        let bytes = std::mem::take(&mut state.bytes);
        drop(state);
        self.display.writable.notify_all();
        drop(bytes);
    }
}

#[cfg(test)]
#[path = "../test/session_output.rs"]
mod tests;
