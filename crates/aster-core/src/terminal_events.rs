use crate::app::{App, Wake};
use crate::panes::PaneId;
use aster_vt::{Sink, VtEvent, multiplexer::Event};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, RwLock, Weak};

const MAX_EVENTS: usize = 4096;
const MAX_BYTES: usize = 8 * 1024 * 1024;
const BATCH: usize = 256;
const GROUP: usize = 32;

type Message = (PaneId, u64, VtEvent);
pub(crate) type Route = Arc<RwLock<(Weak<Mutex<Queue>>, Wake)>>;

#[derive(Default)]
pub(crate) struct Queue {
    messages: VecDeque<Message>,
    spare: Vec<Message>,
    bytes: usize,
    skipped: bool,
}

fn layout_bytes(layout: &aster_vt::multiplexer::Layout) -> usize {
    use aster_vt::multiplexer::Layout;
    match layout {
        Layout::Pane(_) => 0,
        Layout::Split { a, b, .. } => 2 * size_of::<Layout>() + layout_bytes(a) + layout_bytes(b),
    }
}

fn payload(event: &VtEvent) -> usize {
    match event {
        VtEvent::Title(text) | VtEvent::ProgramWaiting(text) | VtEvent::Clipboard(text) | VtEvent::CloseNotification(text) => text.capacity(),
        VtEvent::Notify { title, body, id, .. } => title.capacity() + body.capacity() + id.capacity(),
        VtEvent::Write(bytes) | VtEvent::Control(Event::Output(_, bytes)) => bytes.capacity(),
        VtEvent::CommandRecorded(c) => std::mem::size_of_val(&**c) + c.text.capacity() + c.timing.cwd.as_ref().map_or(0, String::capacity),
        VtEvent::Control(Event::Listed(_, _, tree, name)) => layout_bytes(tree) + name.capacity(),
        VtEvent::Control(Event::Tree(_, tree)) => layout_bytes(tree),
        VtEvent::Control(Event::Name(_, name)) => name.capacity(),
        _ => 0,
    }
}

fn optional(event: &VtEvent) -> bool {
    matches!(event, VtEvent::Bell | VtEvent::ResetTitle | VtEvent::Title(_) | VtEvent::ProgramWaiting(_) |
        VtEvent::Clipboard(_) | VtEvent::Notify { .. } | VtEvent::Control(Event::Output(..)) | VtEvent::CommandRecorded(_))
}

impl Queue {
    fn push(&mut self, message: Message) -> bool {
        let wake = self.messages.is_empty() && !self.skipped;
        if let (VtEvent::Write(next), Some((pane, generation, VtEvent::Write(data)))) = (&message.2, self.messages.back_mut()) {
            if (message.0, message.1) == (*pane, *generation) && data.len() + next.len() <= 64 * 1024 {
                let capacity = data.capacity();
                data.extend_from_slice(next);
                self.bytes += data.capacity() - capacity;
                return wake;
            }
        }
        let size = payload(&message.2);
        if matches!(message.2, VtEvent::Title(_) | VtEvent::ResetTitle) {
            if let Some((pane, generation, event @ (VtEvent::Title(_) | VtEvent::ResetTitle))) = self.messages.back_mut() {
                if (*pane, *generation) == (message.0, message.1) {
                    let retained = self.bytes - payload(event);
                    if size <= MAX_BYTES.saturating_sub(retained) {
                        *event = message.2;
                        self.bytes = retained + size;
                    } else { self.skipped = true; }
                    return wake;
                }
            }
        }
        if optional(&message.2) && (self.messages.len() >= MAX_EVENTS || size > MAX_BYTES.saturating_sub(self.bytes)) {
            self.skipped = true;
            return wake;
        }
        self.bytes += size;
        self.messages.push_back(message);
        wake
    }

    fn pop(&mut self) -> Option<Message> {
        let message = self.messages.pop_front()?;
        self.bytes -= payload(&message.2);
        Some(message)
    }

    fn take_group(&mut self, group: &mut Vec<Message>, remaining: usize) {
        if group.capacity() == 0 { *group = std::mem::take(&mut self.spare); }
        while group.len() < remaining.min(GROUP) {
            let Some((_, _, event)) = self.messages.front() else { break };
            let simple = matches!(event, VtEvent::Write(_) | VtEvent::Title(_) | VtEvent::ResetTitle);
            if !simple && !group.is_empty() { break; }
            group.push(self.pop().unwrap());
            if !simple { break; }
        }
    }

    fn extract(&mut self, pane: PaneId) -> Vec<Message> {
        let mut selected = Vec::new();
        for _ in 0..self.messages.len() {
            let Some(message) = self.messages.pop_front() else { break };
            if message.0 == pane {
                self.bytes -= payload(&message.2);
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
        let mut remaining = BATCH;
        let mut group = Vec::new();
        let (skipped, more) = loop {
            let mut queue = self.events.lock().unwrap();
            if remaining == 0 || queue.messages.is_empty() {
                if group.capacity() != 0 { queue.spare = group; }
                break (std::mem::take(&mut queue.skipped), !queue.messages.is_empty());
            }
            queue.take_group(&mut group, remaining);
            drop(queue);
            remaining -= group.len();
            for (id, generation, event) in group.drain(..) {
                self.apply_terminal_event(id, generation, event);
            }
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
