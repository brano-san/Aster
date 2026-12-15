use std::io;
use std::time::Duration;

#[derive(Default)]
pub struct AcceptRetry {
    failures: u32,
}

impl AcceptRetry {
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

#[cfg(test)]
#[path = "../test/accept.rs"]
mod tests;
