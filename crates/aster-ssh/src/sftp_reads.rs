use tokio_util::sync::CancellationToken;
use crate::sftp::{until_cancelled, Files, Reply, Request, ViewError, MAX_PATH_BYTES};
use crossbeam_channel::{bounded, Receiver, Sender};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};

const NAVIGATION: usize = 0;
const PREVIEW: usize = 1;
const DOCUMENT: usize = 2;
const WAITING: usize = 32;

pub(crate) async fn read_body(mut file: impl AsyncRead + Unpin, header: &[u8], limit: usize) -> Result<Vec<u8>, ViewError> {
    let remote = |e: std::io::Error| ViewError::Remote(e.to_string());
    let mut bytes = Vec::with_capacity(4096.min(limit));
    bytes.extend_from_slice(header);
    while bytes.len() < limit {
        if bytes.len() == bytes.capacity() {
            bytes.reserve_exact(bytes.len().min(limit - bytes.len()));
        }
        let remaining = (limit - bytes.len()) as u64;
        if (&mut file).take(remaining).read_buf(&mut bytes).await.map_err(remote)? == 0 { return Ok(bytes); }
    }
    if file.read(&mut [0]).await.map_err(remote)? == 0 { Ok(bytes) } else { Err(ViewError::Limit((limit >> 10) as u64)) }
}

fn lane(request: &Request) -> Option<usize> {
    match request {
        Request::List { .. } | Request::OpenLink { .. } => Some(NAVIGATION),
        Request::View { preview: true, target: None, .. } => Some(PREVIEW),
        Request::View { .. } => Some(DOCUMENT),
        _ => None,
    }
}

pub struct ReadReply {
    pub id: u64,
    pub reply: Reply,
    pub lease: ReadLease,
}

pub struct ReadLease {
    cancel: Arc<CancellationToken>,
    queue: std::sync::Weak<Queue>,
    index: usize,
    _permit: Option<OwnedSemaphorePermit>,
}

impl ReadLease {
    pub fn is_current(&self) -> bool {
        let Some(queue) = self.queue.upgrade() else { return false };
        let state = queue.state.lock().unwrap();
        !state.closed && (self.index == DOCUMENT || state.lanes[self.index].current.as_ref().is_some_and(|(_, c)| Arc::ptr_eq(c, &self.cancel)))
    }
}

struct Ticket {
    id: u64,
    sender: Sender<ReadReply>,
}

struct Read {
    request: Request,
    ticket: Option<Ticket>,
    cancel: Arc<CancellationToken>,
}

impl Read {
    fn send(self, reply: Reply, permit: Option<OwnedSemaphorePermit>, queue: &Arc<Queue>, legacy: &Sender<Reply>) {
        if let Some(ticket) = self.ticket {
            let lease = ReadLease { cancel: self.cancel, queue: Arc::downgrade(queue), index: lane(&self.request).unwrap(), _permit: permit };
            let _ = ticket.sender.send(ReadReply { id: ticket.id, reply, lease });
        } else {
            let _ = legacy.send(reply);
        }
    }
}

struct Lane {
    waiting: VecDeque<Read>,
    current: Option<(Option<u64>, Arc<CancellationToken>)>,
    running: bool,
    budget: Arc<Semaphore>,
}

impl Default for Lane {
    fn default() -> Self {
        Self { waiting: Default::default(), current: None, running: false, budget: Arc::new(Semaphore::new(1)) }
    }
}

#[derive(Default)]
struct State {
    generation: u64,
    lanes: [Lane; 3],
    bytes: usize,
    closed: bool,
}

impl State {
    fn invalidate(&mut self, index: usize) {
        let lane = &mut self.lanes[index];
        if let Some((_, cancel)) = lane.current.take() { cancel.cancel(); }
        for old in lane.waiting.drain(..) { self.bytes -= old.request.path_bytes(); }
    }

    fn push(&mut self, index: usize, request: Request, ticket: Option<Ticket>) -> Result<(), Request> {
        if self.closed { return Err(request); }
        if index == NAVIGATION { self.invalidate(PREVIEW); }
        if index != DOCUMENT { self.invalidate(index); }
        let bytes = request.path_bytes();
        let lane = &mut self.lanes[index];
        if bytes > MAX_PATH_BYTES - self.bytes || lane.waiting.len() == WAITING { return Err(request); }
        self.bytes += bytes;
        let cancel = Arc::new(CancellationToken::new());
        if index != DOCUMENT { lane.current = Some((ticket.as_ref().map(|t| t.id), cancel.clone())); }
        lane.waiting.push_back(Read { request, ticket, cancel });
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct Queue {
    pub edits: crate::sftp_edits::Edits,
    state: Mutex<State>,
    pub wake: Notify,
    #[cfg(test)]
    pub retired: Notify,
}

pub struct ReadClient(pub(crate) Arc<Queue>, Arc<Owner>);

impl Clone for ReadClient {
    fn clone(&self) -> Self { Self(self.0.clone(), self.1.clone()) }
}

struct Owner(std::sync::Weak<Queue>);

impl Drop for Owner {
    fn drop(&mut self) {
        if let Some(queue) = self.0.upgrade() { queue.edits.close(); }
    }
}

impl ReadClient {
    pub(crate) fn new(queue: Arc<Queue>) -> Self {
        let owner = Arc::new(Owner(Arc::downgrade(&queue)));
        Self(queue, owner)
    }

    pub fn submit(&self, id: u64, request: Request) -> Result<Receiver<ReadReply>, Request> {
        let Some(index) = lane(&request) else { return Err(request) };
        let (sender, receiver) = bounded(1);
        self.0.state.lock().unwrap().push(index, request, Some(Ticket { id, sender }))?;
        self.0.wake.notify_one();
        Ok(receiver)
    }

    pub fn cancel_preview(&self, id: u64) {
        let mut state = self.0.state.lock().unwrap();
        if matches!(state.lanes[PREVIEW].current, Some((Some(current), _)) if current == id) {
            state.invalidate(PREVIEW);
        }
    }
}

impl Queue {
    pub fn navigation_replaced(&self, cancel: &CancellationToken) -> bool {
        let state = self.state.lock().unwrap();
        state.closed || state.lanes[NAVIGATION].current.as_ref().is_some_and(|(_, active)| !std::ptr::eq(active.as_ref(), cancel))
    }

    pub fn idle(&self) -> bool {
        self.state.lock().unwrap().lanes.iter().all(|lane| !lane.running)
    }

    pub fn pending(&self) -> bool {
        self.state.lock().unwrap().lanes.iter().any(|lane| !lane.waiting.is_empty())
    }

    pub fn fail(self: &Arc<Self>, error: &str, legacy: &Sender<Reply>) {
        let mut state = self.state.lock().unwrap();
        for lane in &mut state.lanes {
            for read in lane.waiting.drain(..) {
                let reply = read.request.failure(error.to_owned());
                read.send(reply, None, self, legacy);
            }
        }
        state.bytes = 0;
    }

    pub fn retire(&self) {
        let mut state = self.state.lock().unwrap();
        state.generation = state.generation.wrapping_add(1);
        for (index, lane) in state.lanes.iter_mut().enumerate() {
            if lane.running && (index == DOCUMENT || lane.waiting.is_empty()) {
                if let Some((_, cancel)) = &lane.current { cancel.cancel(); }
            }
            lane.running = false;
        }
        #[cfg(test)]
        self.retired.notify_one();
        if state.lanes.iter().any(|lane| !lane.waiting.is_empty()) { self.wake.notify_one(); }
    }

    pub fn close(&self) {
        self.edits.close();
        let mut state = self.state.lock().unwrap();
        state.closed = true;
        for i in 0..state.lanes.len() { state.invalidate(i); }
    }

    pub fn enqueue(&self, request: Request, legacy: &Sender<Reply>) -> Result<(), Request> {
        let Some(index) = lane(&request) else { return Err(request) };
        let queued = self.state.lock().unwrap().push(index, request, None);
        if let Err(request) = queued {
            let _ = legacy.send(request.failure("SFTP request queue limit exceeded".into()));
        }
        Ok(())
    }
}

impl Files {
    pub(crate) fn dispatch_reads(&self) {
        let mut state = self.reads.state.lock().unwrap();
        let generation = state.generation;
        for (index, lane) in state.lanes.iter_mut().enumerate() {
            if !lane.running && !lane.waiting.is_empty() {
                lane.running = true;
                tokio::spawn(self.clone().read_next(index, generation, lane.budget.clone()));
            }
        }
    }

    async fn read_next(self, index: usize, generation: u64, budget: Arc<Semaphore>) {
        loop {
            let read = {
                let mut state = self.reads.state.lock().unwrap();
                if generation != state.generation { return; }
                let lane = &mut state.lanes[index];
                let Some(read) = lane.waiting.pop_front() else {
                    lane.running = false;
                    drop(state);
                    if self.recycle_pending() { self.reads.wake.notify_one(); }
                    return;
                };
                if index == DOCUMENT { lane.current = Some((None, read.cancel.clone())); }
                state.bytes -= read.request.path_bytes();
                read
            };
            let result = until_cancelled(&read.cancel, async {
                let permit = budget.clone().acquire_owned().await.unwrap();
                if read.ticket.is_none() {
                    while self.replies.len() >= 2 {
                        tokio::time::sleep(std::time::Duration::from_millis(16)).await;
                    }
                }
                let reply = self.run(&read.request, &read.cancel, None).await.unwrap_or_else(|e| read.request.failure(e));
                Ok((reply, permit))
            }).await;
            if let Ok((reply, permit)) = result {
                self.publish_read(index, generation, read, reply, permit).await;
            } else if self.reads.state.lock().unwrap().generation != generation {
                let reply = read.request.failure("SFTP channel closed".into());
                read.send(reply, None, &self.reads, &self.replies);
                return;
            }
        }
    }

    async fn publish_read(&self, index: usize, generation: u64, read: Read, mut reply: Reply, permit: OwnedSemaphorePermit) {
        loop {
            {
                let state = self.reads.state.lock().unwrap();
                if state.closed { return; }
                if state.generation != generation {
                    let failure = read.request.failure("SFTP channel closed".into());
                    drop(state);
                    read.send(failure, None, &self.reads, &self.replies);
                    return;
                }
                if state.lanes[index].current.as_ref().is_none_or(|(_, c)| !Arc::ptr_eq(c, &read.cancel)) { return; }
                if read.ticket.is_some() {
                    read.send(reply, Some(permit), &self.reads, &self.replies);
                    return;
                }
                match self.replies.try_send(reply) {
                    Err(crossbeam_channel::TrySendError::Full(pending)) => reply = pending,
                    _ => return,
                }
            }
            tokio::select! {
                _ = read.cancel.cancelled() => continue,
                _ = tokio::time::sleep(std::time::Duration::from_millis(16)) => {}
            }
        }
    }
}

pub(crate) struct Session(pub Arc<Queue>, pub Sender<Reply>);

impl Drop for Session {
    fn drop(&mut self) {
        self.0.fail("connection closed", &self.1);
        self.0.close();
    }
}

#[cfg(test)]
#[path = "../test/sftp_reads.rs"]
mod tests;
