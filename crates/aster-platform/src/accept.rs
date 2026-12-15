use std::io;
use std::time::Duration;

#[derive(Default)]
pub struct AcceptRetry {
    failures: u32,
}

impl AcceptRetry {
    pub fn poll<T>(&mut self, accept: impl FnOnce() -> io::Result<Option<T>>, pause: impl FnOnce(Duration), log: impl FnOnce(io::ErrorKind)) -> io::Result<Option<T>> {
        match accept() {
            Ok(accepted) => { self.reset(); Ok(accepted) }
            Err(error) => {
                let kind = error.kind();
                if self.wait(error, pause)? { log(kind); }
                Ok(None)
            }
        }
    }

    pub fn reset(&mut self) { self.failures = 0; }

    pub fn wait(&mut self, error: io::Error, pause: impl FnOnce(Duration)) -> io::Result<bool> {
        match error.kind() {
            io::ErrorKind::Interrupted => return Ok(false),
            io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported => return Err(error),
            _ => {}
        }
        let delay = 1u64 << self.failures.min(10);
        self.failures = self.failures.saturating_add(1);
        pause(Duration::from_millis(delay.min(1000)));
        Ok(self.failures.is_power_of_two())
    }
}

#[derive(Default)]
pub struct Completion(Option<io::Result<()>>);

impl Completion {
    pub fn replace<T>(&mut self, pending: &mut T, ready: impl FnOnce(&mut T) -> io::Result<bool>, create: impl FnOnce() -> io::Result<T>) -> io::Result<Option<T>> {
        if self.0.is_none() {
            self.0 = Some(match ready(pending) {
                Ok(false) => return Ok(None),
                Ok(true) => Ok(()),
                Err(error) => Err(error),
            });
        }
        let next = create()?;
        let completed = std::mem::replace(pending, next);
        self.0.take().unwrap()?;
        Ok(Some(completed))
    }
}

#[cfg(test)]
#[path = "../test/accept.rs"]
mod tests;
