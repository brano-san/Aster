use crossbeam_channel::{Receiver, Sender};
use std::io::{self, Read};

pub(crate) struct Output {
    queue: Queue,
    cursor: aster_platform::chunk_reader::Cursor,
    drained: Option<Sender<()>>,
}

struct Queue {
    rx: Receiver<Vec<u8>>,
    drain: Option<aster_ssh::client::OutputDrain>,
    #[cfg(test)]
    notifications: std::sync::atomic::AtomicUsize,
}

impl Queue {
    fn next(&self, wait: bool) -> Option<Vec<u8>> {
        let block = if wait { self.rx.recv().ok() } else { self.rx.try_recv().ok() }?;
        if let Some(drain) = &self.drain {
            drain.dequeued();
            #[cfg(test)]
            self.notifications.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        Some(block)
    }
}

impl Output {
    pub fn ssh(rx: Receiver<Vec<u8>>, drain: aster_ssh::client::OutputDrain) -> Self {
        let mut output = Self::new(rx, None);
        output.queue.drain = Some(drain);
        output
    }

    pub(crate) fn new(rx: Receiver<Vec<u8>>, drained: Option<Sender<()>>) -> Self {
        let queue = Queue { rx, drain: None, #[cfg(test)] notifications: Default::default() };
        Self { queue, cursor: Default::default(), drained }
    }
}

pub fn read_block(reader: &mut dyn aster_platform::OutputReader, buffer: &mut Vec<u8>) -> io::Result<usize> {
    if let Some(output) = (reader as &mut dyn std::any::Any).downcast_mut::<Output>() {
        let n = output.cursor.batch(buffer, || output.queue.next(true), || output.queue.next(false));
        if n == 0 { output.drained = None; }
        return Ok(n);
    }
    aster_platform::host::read_output(reader, buffer)
}

impl Read for Output {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let n = self.cursor.read(out, || self.queue.next(true));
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
        let ticket = self.ticket();
        move || ticket.is_some_and(|ticket| self.publish(ticket, std::iter::once(bytes.as_slice())))
    }

    pub fn stage_echo(&self, echo: aster_proto::stream::Echo) -> impl FnOnce() -> bool + '_ {
        let ticket = self.ticket();
        move || ticket.is_some_and(|ticket| self.publish(ticket, echo.segments()))
    }

    fn ticket(&self) -> Option<u64> {
        let mut state = self.state.lock().unwrap();
        if state.finished || state.aborted { return None; }
        let ticket = state.issued;
        state.issued = ticket.wrapping_add(1);
        Some(ticket)
    }

    fn publish<'a>(&self, ticket: u64, mut segments: impl Iterator<Item = &'a [u8]>) -> bool {
        let mut state = self.state.lock().unwrap();
        let mut bytes = segments.next().unwrap_or_default();
        loop {
            if state.aborted { return false; }
            if state.turn != ticket || !bytes.is_empty() && state.bytes.len() == DISPLAY_LIMIT {
                if state.stopping {
                    state.aborted = true;
                    self.writable.notify_all();
                    self.readable.notify_one();
                    return false;
                }
                state = self.writable.wait(state).unwrap();
                continue;
            }
            if bytes.is_empty() {
                state.turn = ticket.wrapping_add(1);
                self.writable.notify_all();
                if state.finished { self.readable.notify_one(); }
                return true;
            }
            let n = bytes.len().min(DISPLAY_LIMIT - state.bytes.len());
            let empty = state.bytes.is_empty();
            aster_platform::chunk_reader::append_bounded(&mut state.bytes, &bytes[..n], DISPLAY_LIMIT);
            if empty || state.bytes.len() == DISPLAY_LIMIT { self.readable.notify_one(); }
            bytes = if n == bytes.len() { segments.next().unwrap_or_default() } else { &bytes[n..] };
        }
    }

    pub fn try_append(&self, bytes: &[u8]) -> io::Result<()> {
        let mut state = self.state.lock().unwrap();
        if state.aborted || state.finished { return Err(io::ErrorKind::BrokenPipe.into()); }
        if state.turn != state.issued || bytes.len() > DISPLAY_LIMIT - state.bytes.len() {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        aster_platform::chunk_reader::append_bounded(&mut state.bytes, bytes, DISPLAY_LIMIT);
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
