use std::cell::RefCell;
use aster_platform::Platform;
use std::io::{self, Read};
use std::process::{Command, Output};
use std::time::{Duration, Instant};

struct Control {
    until: Instant,
    cancelled: Box<dyn Fn() -> bool>,
}

thread_local! {
    static CURRENT: RefCell<Option<Control>> = const { RefCell::new(None) };
}

pub fn within<T>(timeout: Duration, cancelled: impl Fn() -> bool + 'static, run: impl FnOnce() -> T) -> T {
    struct Restore(Option<Control>);
    impl Drop for Restore {
        fn drop(&mut self) { CURRENT.set(self.0.take()); }
    }
    let _restore = Restore(CURRENT.replace(Some(Control { until: Instant::now() + timeout, cancelled: Box::new(cancelled) })));
    run()
}

pub fn check() -> io::Result<()> {
    CURRENT.with_borrow(|control| match control {
        Some(c) if (c.cancelled)() => Err(io::ErrorKind::Interrupted.into()),
        Some(c) if Instant::now() >= c.until => Err(io::ErrorKind::TimedOut.into()),
        _ => Ok(()),
    })
}

const LIMIT: usize = 8 * 1024 * 1024;

fn read(mut input: &mut dyn Read, diagnostics: bool) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let len = if diagnostics { 8192 } else { LIMIT + 1 };
    (&mut input).take(len as u64).read_to_end(&mut bytes)?;
    if bytes.len() > LIMIT { return Err(io::ErrorKind::FileTooLarge.into()); }
    if diagnostics { io::copy(input, &mut io::sink())?; }
    Ok(bytes)
}

pub fn collect<T, U>(
    child: &mut std::process::Child,
    stop_tree: Box<dyn FnOnce()>,
    replies: std::sync::mpsc::Receiver<T>,
    mut receive: impl FnMut(T) -> io::Result<Option<U>>,
    complete: impl Fn(&U) -> bool,
) -> io::Result<(std::process::ExitStatus, U)> {
    let deadline = Instant::now() + Duration::from_secs(300);
    let result = (|| {
        let mut output = None;
        loop {
            check()?;
            if Instant::now() >= deadline { return Err(io::ErrorKind::TimedOut.into()); }
            if let Some(value) = output.take() {
                if complete(&value) { return Ok((None, value)); }
                if let Some(status) = child.try_wait()? { return Ok((Some(status), value)); }
                output = Some(value);
                std::thread::sleep(Duration::from_millis(5));
            } else {
                match replies.recv_timeout(Duration::from_millis(25)) {
                    Ok(reply) => output = receive(reply)?,
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Err(io::ErrorKind::BrokenPipe.into()),
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                }
            }
        }
    })();
    match result {
        Ok((Some(status), value)) => Ok((status, value)),
        other => {
            stop_tree();
            let _ = child.kill();
            let status = child.wait()?;
            other.map(|(_, value)| (status, value))
        }
    }
}

pub fn run<P: Platform>(command: Command) -> io::Result<Output> {
    run_with::<P>(command, |input| read(input, false))
}

type Filter = fn(&mut dyn Read) -> io::Result<Vec<u8>>;

pub fn run_with<P: Platform>(command: Command, receive: Filter) -> io::Result<Output> {
    run_filtered::<P>(command, receive, |input| read(input, true))
}

pub fn run_filtered<P: Platform>(mut command: Command, receive: Filter, diagnostics: Filter) -> io::Result<Output> {
    check()?;
    let (stdout, out) = io::pipe()?;
    let (stderr, err) = io::pipe()?;
    let (tx, rx) = std::sync::mpsc::channel();
    let other = tx.clone();
    #[cfg(test)]
    let ready = tests::fixture(&mut command);
    let _stdout = P::child_pipe(stdout)?.spawn(move |input| {
        #[cfg(test)]
        if let Some(ready) = ready { tests::signal(input, ready); }
        let _ = tx.send((false, receive(input)));
    })?;
    let _stderr = P::child_pipe(stderr)?.spawn(move |input| { let _ = other.send((true, diagnostics(input))); })?;
    let mut task = P::spawn_task(command.stdout(out).stderr(err))?;
    drop(command);
    let mut buffers = [None, None];
    let (status, [stdout, stderr]) = collect(&mut task.child, task.stop_tree, rx, |(diagnostics, bytes)| {
        buffers[usize::from(diagnostics)] = Some(bytes?);
        Ok(if buffers.iter().all(Option::is_some) { Some(std::mem::take(&mut buffers).map(Option::unwrap)) } else { None })
    }, |_| false)?;
    Ok(Output { status, stdout, stderr })
}

#[cfg(test)]
pub(crate) use tests::arm;

#[cfg(test)]
#[path = "../test/command_output.rs"]
mod tests;
