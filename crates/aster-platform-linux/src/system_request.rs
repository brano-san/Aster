use std::io::{self, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::process::CommandExt;
use crate::poll::{nonblocking, poll};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const MAX_OUTPUT: usize = 1024 * 1024;
pub const QUERY_TIMEOUT: Duration = Duration::from_secs(5);
pub const STORE_TIMEOUT: Duration = Duration::from_secs(30);

fn remaining(deadline: Instant) -> io::Result<Duration> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() { return Err(io::ErrorKind::TimedOut.into()); }
    Ok(left)
}

fn wait(pipe: &impl AsFd, events: i16, deadline: Instant, active: &dyn Fn() -> bool) -> io::Result<()> {
    loop {
        if !active() { return Err(io::ErrorKind::Interrupted.into()); }
        let millis = remaining(deadline)?.as_millis().clamp(1, 100) as i32;
        match poll([(pipe.as_fd(), events)], millis) {
            Ok([0]) => {}
            Ok(_) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

fn communicate(child: &mut Child, input: Option<&[u8]>, deadline: Instant, limit: usize, active: &dyn Fn() -> bool) -> io::Result<Vec<u8>> {
    if let Some(mut bytes) = input {
        let mut writer = child.stdin.take().ok_or(io::ErrorKind::BrokenPipe)?;
        nonblocking(&writer)?;
        while !bytes.is_empty() {
            wait(&writer, libc::POLLOUT, deadline, active)?;
            match writer.write(bytes) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => bytes = &bytes[n..],
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => {}
                Err(e) => return Err(e),
            }
        }
    }
    let mut output = Vec::new();
    if let Some(mut reader) = child.stdout.take() {
        nonblocking(&reader)?;
        let mut buf = [0; 8192];
        loop {
            wait(&reader, libc::POLLIN, deadline, active)?;
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) if output.len() + n <= limit => output.extend_from_slice(&buf[..n]),
                Ok(_) => return Err(io::ErrorKind::InvalidData.into()),
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => {}
                Err(e) => return Err(e),
            }
        }
    }
    loop {
        if !active() { return Err(io::ErrorKind::Interrupted.into()); }
        if let Some(status) = child.try_wait()? {
            return if status.success() { Ok(output) } else { Err(io::Error::other("system request failed")) };
        }
        std::thread::sleep(remaining(deadline)?.min(Duration::from_millis(10)));
    }
}

pub fn finish(child: &mut Child, input: Option<&[u8]>, timeout: Duration) -> io::Result<Vec<u8>> {
    finish_while(child, input, timeout, MAX_OUTPUT, &|| true)
}

pub fn finish_while(child: &mut Child, input: Option<&[u8]>, timeout: Duration, limit: usize, active: &dyn Fn() -> bool) -> io::Result<Vec<u8>> {
    let result = communicate(child, input, Instant::now() + timeout, limit, active);
    if result.is_err() {
        let _ = child.kill();
        child.wait()?;
    }
    result
}

pub fn run(command: &mut Command, output: bool, timeout: Duration) -> io::Result<Vec<u8>> {
    let stdout = if output { Stdio::piped() } else { Stdio::null() };
    let mut child = command.stdin(Stdio::null()).stdout(stdout).stderr(Stdio::null()).process_group(0).spawn()?;
    let result = communicate(&mut child, None, Instant::now() + timeout, MAX_OUTPUT, &|| true);
    if result.is_err() {
        if matches!(child.try_wait(), Ok(None)) { unsafe { libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL); } }
        child.wait()?;
    }
    result
}

#[cfg(test)]
#[path = "../test/system_request.rs"]
mod tests;
