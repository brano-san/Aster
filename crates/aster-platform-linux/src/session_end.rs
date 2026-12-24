use std::future::poll_fn;
use std::io;
use std::task::Poll;
use std::time::Duration;
use tokio::signal::unix::{signal, Signal, SignalKind};
use tokio::time::{timeout_at, Instant};

const EXIT_LIMIT: Duration = Duration::from_secs(5);
const REPEAT_AFTER: Duration = Duration::from_secs(1);
const WATCHED: [i32; 3] = [libc::SIGTERM, libc::SIGINT, libc::SIGHUP];

fn ignored(number: i32) -> bool {
    let mut current: libc::sigaction = unsafe { std::mem::zeroed() };
    unsafe { libc::sigaction(number, std::ptr::null(), &mut current) == 0 && current.sa_sigaction == libc::SIG_IGN }
}

fn forces_exit(number: i32, since_first: Duration) -> bool {
    matches!(number, libc::SIGTERM | libc::SIGINT) && since_first >= REPEAT_AFTER
}

struct Signals(Vec<(i32, Signal)>);

impl Signals {
    fn listen() -> io::Result<Self> {
        WATCHED.into_iter().filter(|number| *number == libc::SIGTERM || !ignored(*number))
            .map(|number| Ok((number, signal(SignalKind::from_raw(number))?))).collect::<io::Result<_>>().map(Self)
    }

    async fn next(&mut self) -> i32 {
        poll_fn(|cx| {
            self.0.iter_mut().find_map(|(number, signal)| signal.poll_recv(cx).is_ready().then_some(*number)).map_or(Poll::Pending, Poll::Ready)
        }).await
    }
}

async fn follow(mut signals: Signals, limit: Duration, ended: impl FnOnce(), force: impl FnOnce(i32)) {
    let first = signals.next().await;
    let started = Instant::now();
    ended();
    let repeated = async {
        loop {
            let number = signals.next().await;
            if forces_exit(number, started.elapsed()) { return number; }
        }
    };
    force(timeout_at(started + limit, repeated).await.unwrap_or(first));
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
