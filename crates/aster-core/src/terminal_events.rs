use crate::app::{App, Wake};
use crate::panes::PaneId;
use aster_vt::{Sink, VtEvent, multiplexer::Event};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, RwLock, Weak};

const MAX_EVENTS: usize = 4096;
const MAX_BYTES: usize = 8 * 1024 * 1024;
const BATCH: usize = 256;

type Message = (PaneId, u64, VtEvent);
pub(crate) type Route = Arc<RwLock<(Weak<Mutex<Queue>>, Wake)>>;

#[derive(Default)]
pub(crate) struct Queue {
    messages: VecDeque<Message>,
    bytes: usize,
    skipped: bool,
}

fn payload(event: &VtEvent) -> Option<usize> {
    match event {
        VtEvent::Bell | VtEvent::ResetTitle => Some(0),
        VtEvent::Title(text) | VtEvent::ProgramWaiting(text) | VtEvent::Clipboard(text) => Some(text.capacity()),
        VtEvent::Notify { title, body, id, .. } => Some(title.capacity() + body.capacity() + id.capacity()),
        VtEvent::Control(Event::Output(_, bytes)) => Some(bytes.capacity()),
        VtEvent::CommandRecorded(c) => Some(c.text.capacity() + c.timing.cwd.as_ref().map_or(0, String::capacity)),
        VtEvent::Write(_) | VtEvent::CloseNotification(_) | VtEvent::ClipboardRead { .. } | VtEvent::Control(_)
        | VtEvent::CommandStarted { .. } | VtEvent::CommandFinished { .. } => None,
    }
}

impl Queue {
    fn push(&mut self, message: Message) -> bool {
        let wake = self.messages.is_empty() && !self.skipped;
        if let Some(size) = payload(&message.2) {
            if self.messages.len() >= MAX_EVENTS || size > MAX_BYTES - self.bytes {
                self.skipped = true;
                return wake;
            }
            self.bytes += size;
        }
        self.messages.push_back(message);
        wake
    }

    fn pop(&mut self) -> Option<Message> {
        let message = self.messages.pop_front()?;
        self.bytes -= payload(&message.2).unwrap_or_default();
        Some(message)
    }

    fn extract(&mut self, pane: PaneId) -> Vec<Message> {
        let mut selected = Vec::new();
        for _ in 0..self.messages.len() {
            let Some(message) = self.messages.pop_front() else { break };
            if message.0 == pane {
                self.bytes -= payload(&message.2).unwrap_or_default();
                selected.push(message);
            } else {
                self.messages.push_back(message);
            }
        }
        selected
    }
}

impl App {
    pub(crate) fn terminal_sink(route: Route, id: PaneId, generation: u64) -> Sink {
        Arc::new(move |event| {
            let target = route.read().unwrap();
            let Some(queue) = target.0.upgrade() else { return };
            let notify = queue.lock().unwrap().push((id, generation, event));
            if notify {
                let wake = target.1.clone();
                drop(target);
                wake();
            }
        })
    }

    pub(crate) fn drain_terminal_events(&mut self) {
        for _ in 0..BATCH {
            let Some((id, generation, event)) = self.events.lock().unwrap().pop() else { break };
            self.apply_terminal_event(id, generation, event);
        }
        let (skipped, more) = {
            let mut queue = self.events.lock().unwrap();
            (std::mem::take(&mut queue.skipped), !queue.messages.is_empty())
        };
        if skipped { self.toast(crate::i18n::t("Some terminal events were skipped").into(), crate::app::TOAST); }
        if more { (self.wake)(); }
    }

    pub(crate) fn flush_pane_events(&mut self, pane: PaneId) {
        let messages = self.events.lock().unwrap().extract(pane);
        for (id, generation, event) in messages { self.apply_terminal_event(id, generation, event); }
    }

    pub(crate) fn transfer_events(&self, route: &Route, pane: PaneId, dest: &App) {
        let mut route = route.write().unwrap();
        let pending = self.events.lock().unwrap().extract(pane);
        *route = (Arc::downgrade(&dest.events), dest.wake.clone());
        let mut target = dest.events.lock().unwrap();
        for message in pending { target.push(message); }
    }
}

#[cfg(test)]
#[path = "../test/terminal_events.rs"]
mod tests;
