use crate::app::App;
use crate::input::{Event, Key};
use crate::pointer::Owner;
use std::time::{Duration, Instant};

const QUIET: Duration = Duration::from_millis(500);

struct Guard {
    owner: Owner,
    until: Instant,
    replaced: bool,
}

#[derive(Default)]
pub(crate) struct Prompts {
    waiting: bool,
    direct: bool,
    guard: Option<Guard>,
}

impl App {
    pub(crate) fn can_prompt(&self) -> bool {
        self.preedit.is_empty() && matches!(self.top_layer(), Owner::Base | Owner::Authentication | Owner::Settings | Owner::Transfers)
    }

    pub(crate) fn claim_prompt(&mut self) -> bool {
        let free = self.can_prompt();
        self.prompt_gate.waiting |= !free;
        free
    }

    pub(crate) fn note_direct_input(&mut self, event: Option<&Event>) {
        self.prompt_gate.direct = event.is_some_and(|event| matches!(event, Event::Key { .. } | Event::NativeKey { .. } | Event::Char(_) | Event::MouseDown { .. } | Event::MouseUp { .. }));
    }

    pub(crate) fn asked_directly(&self) -> bool {
        self.prompt_gate.direct && !self.prompt_gate.waiting
    }

    pub(crate) fn guard_prompt(&mut self) {
        self.prompt_gate.guard = Some(Guard { owner: self.top_layer(), until: self.clock() + QUIET, replaced: false });
    }

    pub(crate) fn guard_replaced_prompt(&mut self) {
        self.prompt_gate.guard = Some(Guard { owner: self.top_layer(), until: self.clock() + QUIET, replaced: true });
    }

    pub(crate) fn release_prompt(&mut self) {
        self.prompt_gate.guard = None;
    }

    pub(crate) fn sync_prompt_guard(&mut self, owner: Owner) {
        self.prompt_gate.guard.take_if(|guard| guard.owner != owner);
    }

    pub(crate) fn prompt_ignores_key(&mut self, owner: Owner, key: Key) -> bool {
        let now = self.clock();
        let repeat = self.key_details.repeat;
        let Some(guard) = self.prompt_gate.guard.as_mut().filter(|guard| guard.owner == owner) else { return false };
        if guard.replaced && key == Key::Escape || now >= guard.until && !repeat {
            self.prompt_gate.guard = None;
            return false;
        }
        guard.until = now + QUIET;
        self.swallow_char = matches!(key, Key::Char(_) | Key::Space | Key::Other);
        true
    }

    pub(crate) fn prompt_ignores_text(&mut self, owner: Owner) -> bool {
        let now = self.clock();
        let Some(guard) = self.prompt_gate.guard.as_mut().filter(|guard| guard.owner == owner && now < guard.until) else { return false };
        guard.until = now + QUIET;
        true
    }

    pub(crate) fn resume_prompts(&mut self) {
        if !self.prompt_gate.waiting || !self.can_prompt() { return; }
        self.prompt_pending_serial();
        self.prompt_gate.waiting = false;
        self.resume_pane_profile_probe();
        self.offer_crash_recovery();
        self.show_transfer_conflict();
        self.show_next_clipboard_write();
        self.advance_macro(self.clock());
        self.offer_extension_grant();
    }
}

#[cfg(test)]
#[path = "../test/prompts.rs"]
mod tests;
