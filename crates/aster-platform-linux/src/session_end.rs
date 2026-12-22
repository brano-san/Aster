use std::future::poll_fn;
use std::io;
use std::task::Poll;
use std::time::Duration;
use tokio::signal::unix::{signal, Signal, SignalKind};

const EXIT_LIMIT: Duration = Duration::from_secs(5);

fn ignored(number: i32) -> bool {
    let mut current: libc::sigaction = unsafe { std::mem::zeroed() };
    unsafe { libc::sigaction(number, std::ptr::null(), &mut current) == 0 && current.sa_sigaction == libc::SIG_IGN }
}

struct Signals {
    terminate: Signal,
    hangup: Option<Signal>,
}

impl Signals {
    fn listen() -> io::Result<Self> {
        let hangup = if ignored(libc::SIGHUP) { None } else { Some(signal(SignalKind::hangup())?) };
        Ok(Self { terminate: signal(SignalKind::terminate())?, hangup })
    }

    async fn next(&mut self) -> i32 {
        poll_fn(|cx| {
            if self.terminate.poll_recv(cx).is_ready() { return Poll::Ready(libc::SIGTERM); }
            if self.hangup.as_mut().is_some_and(|hangup| hangup.poll_recv(cx).is_ready()) { return Poll::Ready(libc::SIGHUP); }
            Poll::Pending
        }).await
    }
}

async fn follow(mut signals: Signals, limit: Duration, ended: impl FnOnce(), force: impl FnOnce(i32)) {
    let first = signals.next().await;
    ended();
    force(tokio::time::timeout(limit, signals.next()).await.unwrap_or(first));
}

pub(crate) fn watch(ended: impl FnOnce() + Send + 'static) {
    let started = std::thread::Builder::new().name("aster-session-end".into()).spawn(move || {
        let result = tokio::runtime::Builder::new_current_thread().enable_all().build().and_then(|runtime| runtime.block_on(async {
            follow(Signals::listen()?, EXIT_LIMIT, ended, |number| unsafe { libc::_exit(128 + number) }).await;
            Ok(())
        }));
        if let Err(error) = result { tracing::warn!("session end signals: {error}"); }
    });
    if let Err(error) = started { tracing::warn!("session end signals: {error}"); }
}

#[cfg(test)]
#[path = "../test/session_end.rs"]
mod tests;
