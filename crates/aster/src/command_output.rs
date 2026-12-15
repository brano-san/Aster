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

type Reply = (bool, io::Result<Vec<u8>>);

fn collect(child: &mut std::process::Child, replies: std::sync::mpsc::Receiver<Reply>) -> io::Result<Output> {
    let mut buffers = [None, None];
    let deadline = Instant::now() + Duration::from_secs(300);
    loop {
        check()?;
        if Instant::now() >= deadline { return Err(io::ErrorKind::TimedOut.into()); }
        if buffers.iter().all(Option::is_some) {
            if let Some(status) = child.try_wait()? {
                let [stdout, stderr] = buffers;
                return Ok(Output { status, stdout: stdout.unwrap(), stderr: stderr.unwrap() });
            }
            std::thread::sleep(Duration::from_millis(5));
        } else {
            match replies.recv_timeout(Duration::from_millis(25)) {
                Ok((diagnostics, bytes)) => buffers[usize::from(diagnostics)] = Some(bytes?),
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Err(io::ErrorKind::BrokenPipe.into()),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }
}

pub fn run<P: Platform>(command: Command) -> io::Result<Output> {
    run_with::<P>(command, |input| read(input, false))
}

pub fn run_with<P: Platform>(mut command: Command, receive: fn(&mut dyn Read) -> io::Result<Vec<u8>>) -> io::Result<Output> {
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
    let _stderr = P::child_pipe(stderr)?.spawn(move |input| { let _ = other.send((true, read(input, true))); })?;
    let mut task = P::spawn_task(command.stdout(out).stderr(err))?;
    drop(command);
    let result = collect(&mut task.child, rx);
    if result.is_err() {
        (task.stop_tree)();
        let _ = task.child.kill();
        task.child.wait()?;
    }
    result
}

#[cfg(test)]
pub(crate) use tests::arm;

#[cfg(test)]
#[path = "../test/command_output.rs"]
mod tests;
