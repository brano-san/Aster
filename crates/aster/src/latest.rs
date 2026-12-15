use aster_core::panes::PaneId;
use aster_platform::WindowId;
use std::collections::{VecDeque, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub struct Job<T> {
    pub window: WindowId,
    pub pane: PaneId,
    pub request: u64,
    pub data: T,
}

#[derive(Default)]
pub struct Queue<T, const LIMIT: usize> {
    pending: VecDeque<Job<T>>,
    running: HashMap<PaneId, (u64, Arc<AtomicBool>)>,
}

impl<T, const LIMIT: usize> Queue<T, LIMIT> {
    pub fn submit(&mut self, job: Job<T>) {
        if let Some(slot) = self.pending.iter_mut().find(|queued| queued.pane == job.pane) { *slot = job; }
        else { self.pending.push_back(job); }
    }

    pub fn next(&mut self) -> Option<(Job<T>, Arc<AtomicBool>)> {
        if self.running.len() >= LIMIT { return None; }
        let index = self.pending.iter().position(|job| !self.running.contains_key(&job.pane))?;
        let job = self.pending.remove(index)?;
        let cancel = Arc::new(AtomicBool::new(false));
        self.running.insert(job.pane, (job.request, cancel.clone()));
        Some((job, cancel))
    }

    pub fn finish(&mut self, pane: PaneId, request: u64) {
        if self.running.get(&pane).is_some_and(|(id, _)| *id == request) { self.running.remove(&pane); }
    }

    pub fn close(&mut self, pane: PaneId) {
        self.pending.retain(|job| job.pane != pane);
        if let Some((_, cancel)) = self.running.get(&pane) { cancel.store(true, Ordering::Release); }
    }
}

#[derive(Default)]
pub struct Tasks {
    pub status: Queue<String, 4>,
    pub suggestions: Queue<(u64, String), 1>,
}

impl Tasks {
    pub fn exit(&mut self, pane: PaneId, current: Option<u64>, generation: u64) -> bool {
        if current != Some(generation) { return false; }
        self.close(pane);
        true
    }

    pub fn close(&mut self, pane: PaneId) {
        self.status.close(pane);
        self.suggestions.close(pane);
    }
}

#[cfg(test)]
#[path = "../test/latest.rs"]
mod tests;
