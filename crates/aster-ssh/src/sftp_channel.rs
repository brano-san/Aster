use super::{open_files, Conn, SessionFiles};
use crate::sftp::{Pending, Reply, Request};
use crate::sftp_reads::Queue;
use crossbeam_channel::Sender;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::oneshot;

pub(super) struct Stream<S> {
    inner: S,
    ended: Option<oneshot::Sender<()>>,
}

impl<S> Stream<S> {
    pub fn monitor(inner: S) -> (Self, oneshot::Receiver<()>) {
        let (ended, receiver) = oneshot::channel();
        (Self { inner, ended: Some(ended) }, receiver)
    }

    fn finish(&mut self) {
        if let Some(ended) = self.ended.take() { let _ = ended.send(()); }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Stream<S> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        let available = buf.remaining();
        let result = Pin::new(&mut self.inner).poll_read(cx, buf);
        if matches!(result, Poll::Ready(Err(_))) || result.is_ready() && available != 0 && buf.remaining() == available { self.finish(); }
        result
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Stream<S> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        let result = Pin::new(&mut self.inner).poll_write(cx, buf);
        if matches!(result, Poll::Ready(Err(_))) || !buf.is_empty() && matches!(result, Poll::Ready(Ok(0))) { self.finish(); }
        result
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        let result = Pin::new(&mut self.inner).poll_flush(cx);
        if matches!(result, Poll::Ready(Err(_))) { self.finish(); }
        result
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        self.finish();
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

enum State<'a> {
    Idle,
    Opening(Pin<Box<dyn Future<Output = Result<SessionFiles, String>> + Send + 'a>>),
    Ready(SessionFiles),
}

pub(super) struct FileChannel<'a> {
    conn: &'a Conn,
    replies: Sender<Reply>,
    reads: Arc<Queue>,
    requests: Pending,
    state: State<'a>,
}

impl<'a> FileChannel<'a> {
    pub fn new(conn: &'a Conn, replies: Sender<Reply>, reads: Arc<Queue>) -> Self {
        Self { conn, requests: Pending::new(replies.clone()), replies, reads, state: State::Idle }
    }

    pub fn attach(&mut self, mut files: SessionFiles) {
        files.0.reads = self.reads.clone();
        files.0.dispatch_reads();
        self.requests.submit(&files.0);
        self.state = State::Ready(files);
    }

    fn refresh(&mut self) {
        if let State::Ready(files) = &mut self.state {
            if !matches!(files.1.try_recv(), Err(oneshot::error::TryRecvError::Empty)) || files.0.recycle_pending() && self.reads.idle() {
                self.state = State::Idle;
            }
        }
    }

    fn open(&mut self) {
        if matches!(self.state, State::Idle) {
            self.state = State::Opening(Box::pin(open_files(self.conn, self.replies.clone())));
        }
    }

    pub fn dispatch(&mut self) {
        self.refresh();
        if let State::Ready(files) = &self.state { files.0.dispatch_reads(); }
        else if self.reads.pending() { self.open(); }
    }

    pub fn submit(&mut self, request: Request) {
        self.refresh();
        if let State::Ready(files) = &self.state {
            files.0.handle(request);
        } else {
            if let Err(request) = self.reads.enqueue(request, &self.replies) { self.requests.push(request); }
            self.open();
        }
    }

    pub async fn ready(&mut self) -> Result<(), String> {
        self.refresh();
        self.open();
        if let State::Opening(opening) = &mut self.state {
            match opening.await {
                Ok(files) => self.attach(files),
                Err(error) => {
                    self.state = State::Idle;
                    self.reads.fail(&error, &self.replies);
                    self.requests.fail(&error);
                    return Err(error);
                }
            }
        }
        Ok(())
    }

    pub async fn changed(&mut self) {
        match &mut self.state {
            State::Idle => std::future::pending().await,
            State::Opening(_) => { let _ = self.ready().await; }
            State::Ready(files) => {
                let _ = (&mut files.1).await;
                self.state = State::Idle;
            }
        }
    }
}
