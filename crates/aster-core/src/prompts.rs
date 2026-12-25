use crate::app::App;
use crate::input::{Event, Key};
use crate::pointer::Owner;
use std::time::{Duration, Instant};

pub(crate) const QUIET: Duration = Duration::from_millis(500);
const COMMIT_PAUSE: Duration = Duration::from_millis(50);

struct Guard {
    owner: Owner,
    until: Instant,
    replaced: bool,
    covered: bool,
    dropped: bool,
}

#[derive(Default)]
pub(crate) struct Prompts {
    waiting: bool,
    direct: bool,
    composed: Option<Instant>,
    guard: Option<Guard>,
}

impl App {
    pub(crate) fn can_prompt(&self) -> bool {
        self.preedit.is_empty() && self.prompt_gate.composed.is_none() && matches!(self.top_layer(), Owner::Base | Owner::Authentication | Owner::Settings | Owner::Transfers)
    }

    pub(crate) fn await_committed_text(&mut self) {
        self.prompt_gate.composed = Some(self.clock() + COMMIT_PAUSE);
        self.schedule_timer();
    }

    pub(crate) fn committed_text_deadline(&self) -> Option<Instant> {
        self.prompt_gate.composed
    }

    pub(crate) fn expire_committed_text(&mut self, now: Instant) {
        self.prompt_gate.composed.take_if(|due| now >= *due);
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

    pub(crate) fn guard_prompt(&mut self, owner: Owner) {
        self.start_guard(owner, false);
    }

    pub(crate) fn guard_late_prompt(&mut self, owner: Owner) {
        if !self.prompt_gate.direct { self.start_guard(owner, false); }
    }

    pub(crate) fn guard_replaced_prompt(&mut self, owner: Owner) {
        self.start_guard(owner, true);
    }

    fn start_guard(&mut self, owner: Owner, replaced: bool) {
        self.prompt_gate.guard = Some(Guard { owner, until: self.clock() + QUIET, replaced, covered: self.top_layer() != owner, dropped: false });
    }

    fn prompt_open(&self, owner: Owner) -> bool {
        match owner {
            Owner::Vault => self.vault_prompt.is_some(),
            Owner::Close => self.close_confirm.is_some(),
            Owner::Paste => self.paste_confirm.is_some(),
            Owner::Overlay => self.overlay.is_some(),
            Owner::Authentication => self.ssh_auth_active(),
            _ => false,
        }
    }

    pub(crate) fn prompt_dropped_text(&self, owner: Owner) -> bool {
        self.prompt_gate.guard.as_ref().is_some_and(|guard| guard.owner == owner && guard.dropped)
    }

    pub(crate) fn release_prompt(&mut self) {
        self.prompt_gate.guard = None;
    }

    pub(crate) fn sync_prompt_guard(&mut self) {
        let Some(mut guard) = self.prompt_gate.guard.take() else { return };
        let now = self.clock();
        let covered = self.top_layer() != guard.owner;
        if !self.prompt_open(guard.owner) || covered && !guard.covered && now >= guard.until { return; }
        if guard.covered && !covered { guard.until = now + QUIET; }
        guard.covered = covered;
        self.prompt_gate.guard = Some(guard);
    }

    pub(crate) fn prompt_guarded(&self, owner: Owner) -> bool {
        let now = self.clock();
        self.prompt_gate.guard.as_ref().is_some_and(|guard| guard.owner == owner && now < guard.until)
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
        guard.dropped |= matches!(key, Key::Char(_) | Key::Space);
        self.dirty |= guard.dropped;
        self.swallow_char = matches!(key, Key::Char(_) | Key::Space | Key::Other);
        true
    }

    pub(crate) fn prompt_ignores_text(&mut self, owner: Owner) -> bool {
        let now = self.clock();
        let Some(guard) = self.prompt_gate.guard.as_mut().filter(|guard| guard.owner == owner) else { return false };
        if now >= guard.until {
            self.prompt_gate.guard = None;
            return false;
        }
        guard.until = now + QUIET;
        guard.dropped = true;
        self.dirty = true;
        true
    }

    pub(crate) fn resume_prompts(&mut self) {
        if !self.prompt_gate.waiting || !self.can_prompt() { return; }
        self.prompt_pending_serial();
        self.prompt_gate.waiting = false;
        self.resume_pane_profile_probe();
        self.offer_crash_recovery();
        self.offer_sync_conflict();
        self.offer_scheme_import();
        self.show_transfer_conflict();
        self.show_next_clipboard_write();
        self.advance_macro(self.clock());
        self.offer_extension_grant();
    }
}

#[cfg(test)]
#[path = "../test/prompts.rs"]
mod tests;
