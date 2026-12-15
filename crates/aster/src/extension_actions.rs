use aster_core::extensions::Action;
use aster_ext::RpcError;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

const MAX_ACTIONS: usize = 64;
const MAX_BYTES: usize = 2 << 20;
const PER_PASS: usize = 16;

#[derive(Default)]
struct Queue {
    revoked: bool,
    pending: VecDeque<(Action, bool)>,
    bytes: usize,
    skipped: usize,
}

#[derive(Clone, Default)]
pub struct Source(Arc<Mutex<Queue>>);

fn bytes(action: &Action) -> usize {
    match action {
        Action::Notify(text) | Action::Clipboard(text) | Action::Write(text) => text.capacity(),
    }
}

impl Source {
    pub fn revoke(&self) {
        let mut queue = self.0.lock().unwrap_or_else(|e| e.into_inner());
        *queue = Queue { revoked: true, ..Default::default() };
    }

    pub fn push(&self, action: Action, notification: bool, post: impl FnOnce(Self)) -> Result<(), RpcError> {
        let merge = notification && matches!(action, Action::Notify(_));
        let mut queue = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if queue.revoked {
            return Err(RpcError { code: -32001, message: "Extension stopped".into(), data: None });
        }
        let replaced = queue.pending.back().filter(|(_, replaceable)| merge && *replaceable).map(|(last, _)| bytes(last));
        let total = queue.bytes - replaced.unwrap_or(0) + bytes(&action);
        if total > MAX_BYTES || (replaced.is_none() && queue.pending.len() >= MAX_ACTIONS) {
            if notification { queue.skipped = queue.skipped.saturating_add(1); }
            return Err(RpcError { code: -32001, message: "Too many pending extension actions".into(), data: None });
        }
        let wake = queue.pending.is_empty();
        if replaced.is_some() {
            queue.pending.pop_back();
            queue.skipped = queue.skipped.saturating_add(1);
        }
        queue.pending.push_back((action, merge));
        queue.bytes = total;
        drop(queue);
        if wake { post(self.clone()); }
        Ok(())
    }

    fn deliver(&self, deliver: impl FnOnce(Action)) -> Option<(bool, usize)> {
        let mut queue = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let (action, _) = queue.pending.pop_front()?;
        queue.bytes -= bytes(&action);
        deliver(action);
        Some((!queue.pending.is_empty(), std::mem::take(&mut queue.skipped)))
    }
}

#[derive(Default)]
pub struct Pending(VecDeque<(String, Source)>);

impl Pending {
    pub fn is_empty(&self) -> bool { self.0.is_empty() }

    pub fn push(&mut self, extension: String, source: Source) {
        self.0.push_back((extension, source));
    }

    pub fn drain(&mut self, mut deliver: impl FnMut(&str, Action)) -> bool {
        for _ in 0..PER_PASS {
            let Some((id, source)) = self.0.pop_front() else { break };
            if let Some((more, skipped)) = source.deliver(|action| deliver(&id, action)) {
                if skipped > 0 { tracing::debug!(extension = %id, skipped, "extension notifications coalesced or dropped"); }
                if more { self.0.push_back((id, source)); }
            }
        }
        !self.0.is_empty()
    }
}

#[cfg(test)]
#[path = "../test/extension_actions.rs"]
mod tests;
