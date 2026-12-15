use crate::sftp::Reply;
use crate::sftp_tree::Progress;
use crossbeam_channel::Sender;
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub(super) const CHUNK: usize = 64 * 1024;
const INTERVAL: Duration = Duration::from_millis(100);

pub(super) struct Reporter {
    replies: Sender<Reply>,
    id: u64,
    next: Instant,
}

impl Reporter {
    pub fn new(replies: Sender<Reply>, id: u64) -> Self {
        Self { replies, id, next: Instant::now() }
    }

    fn update(&mut self, now: Instant, done: u64, total: u64) {
        if now >= self.next {
            self.next = now + INTERVAL;
            let _ = self.replies.send(Reply::Progress { id: self.id, done, total });
        }
    }
}

impl Progress for Reporter {
    fn advance(&mut self, done: u64, total: u64) {
        if total == 0 || done < total { self.update(Instant::now(), done, total); }
    }

    fn finish(&mut self, done: u64) {
        let _ = self.replies.send(Reply::Progress { id: self.id, done, total: done });
    }
}

pub(super) struct Transfer<'a> {
    progress: &'a mut dyn Progress,
    total: Option<u64>,
    done: u64,
    buffer: Vec<u8>,
}

impl<'a> Transfer<'a> {
    pub fn new(progress: &'a mut dyn Progress, total: Option<u64>) -> Self {
        Self { progress, total, done: 0, buffer: Vec::new() }
    }

    pub async fn copy(&mut self, from: &mut (impl AsyncRead + Unpin), to: &mut (impl AsyncWrite + Unpin), expected: Option<u64>) -> std::io::Result<()> {
        let mut copied = 0u64;
        self.buffer.resize(CHUNK, 0);
        loop {
            let n = from.read(&mut self.buffer).await?;
            if n == 0 {
                if expected.is_some_and(|size| copied != size) {
                    return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "source file shrank during transfer"));
                }
                return Ok(());
            }
            copied += n as u64;
            if expected.is_some_and(|size| copied > size) {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "source file grew during transfer"));
            }
            to.write_all(&self.buffer[..n]).await?;
            self.done = self.done.saturating_add(n as u64);
            self.progress.advance(self.done, self.total.map_or(0, |total| total.max(self.done)));
        }
    }

    #[cfg(test)]
    pub fn capacity(&self) -> usize { self.buffer.capacity() }

    pub fn finish(self) { self.progress.finish(self.done); }
}

#[cfg(test)]
#[path = "../test/sftp_transfer.rs"]
mod tests;
