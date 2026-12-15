use std::time::{Duration, Instant};

#[derive(Default)]
pub struct IdleUploads(std::collections::HashMap<aster_platform::WindowId, Instant>);

impl IdleUploads {
    pub fn submitted(&mut self, id: aster_platform::WindowId, uploads: &mut aster_gfx::text::Uploads) {
        uploads.clear();
        if uploads.data.capacity() > 16 * 1024 * 1024 {
            self.0.insert(id, Instant::now() + Duration::from_secs(2));
        } else if !self.0.is_empty() { self.0.remove(&id); }
    }

    pub fn hidden(&mut self, id: aster_platform::WindowId, uploads: &mut aster_gfx::text::Uploads) {
        self.0.remove(&id);
        uploads.release_idle();
    }

    pub fn expire(&mut self, now: Instant, mut release: impl FnMut(aster_platform::WindowId)) -> Option<Instant> {
        let mut next = None;
        self.0.retain(|&id, at| {
            if *at <= now {
                release(id);
                return false;
            }
            next = Some(next.map_or(*at, |previous: Instant| previous.min(*at)));
            true
        });
        next
    }
}

const DELAYS: [u64; 3] = [100, 400, 1600];

#[derive(Default)]
pub struct Retry {
    attempts: usize,
    retry: Option<Instant>,
    model: Option<Instant>,
}

impl Retry {
    pub fn ready(&self) -> bool { self.attempts <= DELAYS.len() && self.retry.is_none() }

    pub fn failed(&mut self, now: Instant) -> Option<u32> {
        let delay = DELAYS.get(self.attempts);
        self.attempts += 1;
        self.retry = Some(now + Duration::from_millis(*delay?));
        Some(self.delay(now))
    }

    pub fn restored(&mut self) {
        self.retry = None;
        self.attempts = 0;
    }

    pub fn shown(&mut self) -> bool {
        if self.attempts <= DELAYS.len() { return false; }
        self.restored();
        true
    }

    pub fn schedule(&mut self, now: Instant, ms: u32) -> u32 {
        self.model = Some(now + Duration::from_millis(ms.into()));
        self.delay(now)
    }

    fn delay(&self, now: Instant) -> u32 {
        let deadline = self.model.into_iter().chain(self.retry).min().expect("timer deadline");
        deadline.saturating_duration_since(now).as_nanos().div_ceil(1_000_000).max(1) as u32
    }

    pub fn on_timer(&mut self, now: Instant, arm: impl FnOnce(u32), redraw: impl FnOnce()) {
        let (retry, next) = self.timer(now);
        if let Some(ms) = next { arm(ms); }
        if retry { redraw(); }
    }

    fn timer(&mut self, now: Instant) -> (bool, Option<u32>) {
        if self.model.is_some_and(|at| at <= now) { self.model = None; }
        let ready = self.retry.is_some_and(|at| at <= now);
        if ready { self.retry = None; }
        (ready, (self.retry.is_some() || self.model.is_some()).then(|| self.delay(now)))
    }
}

#[cfg(test)]
#[path = "../test/render_state.rs"]
mod tests;
