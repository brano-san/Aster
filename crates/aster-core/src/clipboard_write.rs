use crate::app::{App, Effect};
use crate::panes::PaneId;
use crate::config::{ClipboardRead, ClipboardWrite};
use crate::input::PasteTarget;
use crate::paste::{PasteButton, PasteReason};
use std::collections::BTreeMap;
use crate::i18n::t;
use std::collections::BTreeSet;

pub const MAX_BYTES: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    Write,
    Ask,
    Drop,
    TooLarge,
}

pub(crate) fn decide(policy: ClipboardWrite, allowed_pane: bool, len: usize) -> Decision {
    if len > MAX_BYTES {
        return Decision::TooLarge;
    }
    match policy {
        ClipboardWrite::Deny => Decision::Drop,
        ClipboardWrite::Allow => Decision::Write,
        ClipboardWrite::Ask if allowed_pane => Decision::Write,
        ClipboardWrite::Ask => Decision::Ask,
    }
}

#[derive(Default)]
pub(crate) struct ClipboardWrites {
    pending: Vec<(PaneId, String)>,
    allowed: BTreeSet<PaneId>,
    read_permissions: BTreeMap<PaneId, (u64, bool)>,
    reads: BTreeMap<PaneId, PasteTarget>,
}

impl ClipboardWrites {
    fn queue(&mut self, pane: PaneId, text: String) {
        if let Some(slot) = self.pending.iter_mut().find(|(id, _)| *id == pane) {
            slot.1 = text;
        } else {
            self.pending.push((pane, text));
        }
    }

    fn idle(&self) -> bool {
        self.pending.is_empty() && self.reads.is_empty()
    }

    fn forget(&mut self, pane: PaneId) {
        self.pending.retain(|(id, _)| *id != pane);
        self.allowed.remove(&pane);
        self.read_permissions.remove(&pane);
        self.reads.remove(&pane);
    }

    fn move_to(&mut self, pane: PaneId, dest: &mut Self) {
        if self.allowed.remove(&pane) { dest.allowed.insert(pane); }
        if let Some(permission) = self.read_permissions.remove(&pane) { dest.read_permissions.insert(pane, permission); }
        if let Some(read) = self.reads.remove(&pane) { dest.reads.insert(pane, read); }
        if let Some(index) = self.pending.iter().position(|(id, _)| *id == pane) { dest.pending.push(self.pending.remove(index)); }
    }
}

impl App {
    pub(crate) fn program_clipboard_read(&mut self, pane: PaneId, generation: u64, selection: u8, bell: bool) {
        let target = PasteTarget::ProgramClipboard { pane, generation, selection, bell };
        let permission = self.clipboard_writes.read_permissions.get(&pane).filter(|(g, _)| *g == generation).map(|p| p.1);
        match (self.config.terminal.clipboard_read, permission) {
            (ClipboardRead::Off, _) | (ClipboardRead::Ask, Some(false)) => {}
            (ClipboardRead::Allow, _) | (ClipboardRead::Ask, Some(true)) => self.read_program_target(target),
            (ClipboardRead::Ask, None) => {
                if self.paste_confirm.as_ref().and_then(|c| c.read) == Some(target) { return; }
                self.clipboard_writes.reads.insert(pane, target);
                self.show_next_clipboard_write();
            }
        }
    }

    fn read_program_target(&mut self, target: PasteTarget) {
        let effect = match target {
            PasteTarget::ProgramClipboard { selection: b'c', .. } => Effect::RequestTargetedPaste(target),
            _ => Effect::RequestPrimaryPaste(target),
        };
        self.effects.push(effect);
    }

    pub(crate) fn decide_program_read(&mut self, target: PasteTarget, button: PasteButton) {
        let PasteTarget::ProgramClipboard { pane, generation, .. } = target else { return };
        if !self.panes.get(&pane).is_some_and(|p| p.generation == generation && p.exited.is_none()) { return; }
        if matches!(button, PasteButton::AllowPane | PasteButton::Deny) {
            self.clipboard_writes.read_permissions.insert(pane, (generation, button == PasteButton::AllowPane));
        }
        if matches!(button, PasteButton::AllowPane | PasteButton::Allow) && self.config.terminal.clipboard_read != ClipboardRead::Off {
            self.read_program_target(target);
        }
    }

    pub(crate) fn finish_program_read(&mut self, pane: PaneId, generation: u64, selection: u8, bell: bool, text: String) {
        if self.config.terminal.clipboard_read == ClipboardRead::Off
            || !self.panes.get(&pane).is_some_and(|p| p.generation == generation && p.exited.is_none()) { return; }
        let encoded = if text.len() > MAX_BYTES { String::new() } else { crate::update::base64_encode(text.as_bytes()) };
        let bytes = format!("\x1b]52;{};{encoded}{}", char::from(selection), if bell { "\x07" } else { "\x1b\\" }).into_bytes();
        self.effects.push(Effect::Write { pane, origin: None, bytes });
    }

    pub(crate) fn clipboard_write_policy(&self, pane: PaneId) -> ClipboardWrite {
        self.panes.get(&pane).and_then(|p| p.profile.clipboard_write).unwrap_or(self.config.terminal.clipboard_write)
    }

    pub(crate) fn program_clipboard_write(&mut self, pane: PaneId, text: String) {
        let allowed = self.clipboard_writes.allowed.contains(&pane);
        match decide(self.clipboard_write_policy(pane), allowed, text.len()) {
            Decision::Write => self.effects.push(Effect::SetClipboard(self.redact_output(text))),
            Decision::Drop => {}
            Decision::TooLarge => self.notify_clipboard_too_large(),
            Decision::Ask => {
                if let Some(confirm) = self.paste_confirm.as_mut().filter(|c| c.read.is_none() && c.source.as_ref().is_some_and(|(id, _)| *id == pane)) {
                    let name = confirm.source.take().map(|(_, name)| name).unwrap_or_default();
                    self.ask_clipboard_write(pane, name, text);
                    self.guard_replaced_prompt(crate::pointer::Owner::Paste);
                } else {
                    self.clipboard_writes.queue(pane, text);
                    self.show_next_clipboard_write();
                }
            }
        }
    }

    fn notify_clipboard_too_large(&mut self) {
        self.toast(t("A program tried to write more than 1 MB to the clipboard; the write was ignored").to_owned(), std::time::Duration::from_secs(4));
    }

    pub(crate) fn show_next_clipboard_write(&mut self) {
        if self.clipboard_writes.idle() || !self.claim_prompt() { return; }
        while let Some((pane, target)) = self.clipboard_writes.reads.pop_first() {
            let PasteTarget::ProgramClipboard { generation, selection, bell, .. } = target else { continue };
            let Some(p) = self.panes.get(&pane).filter(|p| p.generation == generation && p.exited.is_none()) else { continue };
            if self.config.terminal.clipboard_read != ClipboardRead::Ask || self.clipboard_writes.read_permissions.get(&pane).is_some_and(|(g, _)| *g == generation) {
                self.program_clipboard_read(pane, generation, selection, bell);
                continue;
            }
            let name = p.name.clone().or_else(|| p.title.clone()).unwrap_or_else(|| p.profile.name.clone());
            self.ask_clipboard_write(pane, name, String::new());
            if let Some(c) = self.paste_confirm.as_mut() {
                c.reason = PasteReason::ClipboardRead;
                c.read = Some(target);
                c.button = 2;
            }
            self.guard_prompt(crate::pointer::Owner::Paste);
            return;
        }
        if self.clipboard_writes.pending.is_empty() { return; }
        let (pane, text) = self.clipboard_writes.pending.remove(0);
        let Some(p) = self.panes.get(&pane) else { return self.show_next_clipboard_write() };
        let name = p.name.clone().or_else(|| p.title.clone()).unwrap_or_else(|| p.profile.name.clone());
        self.ask_clipboard_write(pane, name, text);
        self.guard_prompt(crate::pointer::Owner::Paste);
    }

    pub(crate) fn allow_clipboard_write(&mut self, pane: PaneId, text: String, remember: bool) {
        if remember && self.panes.contains_key(&pane) {
            self.clipboard_writes.allowed.insert(pane);
        }
        self.effects.push(Effect::SetClipboard(self.redact_output(text)));
    }

    pub(crate) fn move_clipboard_requests(&mut self, pane: PaneId, dest: &mut App) {
        if let Some(asked) = self.paste_confirm.take_if(|c| c.source.as_ref().is_some_and(|(id, _)| *id == pane)) {
            match asked.read {
                Some(target) => { self.clipboard_writes.reads.entry(pane).or_insert(target); }
                None => self.clipboard_writes.queue(pane, asked.text),
            }
        }
        self.clipboard_writes.move_to(pane, &mut dest.clipboard_writes);
    }

    pub(crate) fn forget_clipboard_writes(&mut self, pane: PaneId) {
        self.clipboard_writes.forget(pane);
        if self.paste_confirm.as_ref().is_some_and(|c| c.source.as_ref().is_some_and(|(id, _)| *id == pane)) {
            self.paste_confirm = None;
            self.dirty = true;
            self.show_next_clipboard_write();
        }
    }
}

#[cfg(test)]
#[path = "../test/clipboard_write.rs"]
mod tests;
