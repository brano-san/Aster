use crate::app::{App, Effect};
use crate::panes::PaneId;
use crate::config::ClipboardWrite;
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
}

impl ClipboardWrites {
    fn queue(&mut self, pane: PaneId, text: String) {
        if let Some(slot) = self.pending.iter_mut().find(|(id, _)| *id == pane) {
            slot.1 = text;
        } else {
            self.pending.push((pane, text));
        }
    }

    fn forget(&mut self, pane: PaneId) {
        self.pending.retain(|(id, _)| *id != pane);
        self.allowed.remove(&pane);
    }
}

impl App {
    pub(crate) fn clipboard_write_policy(&self, pane: PaneId) -> ClipboardWrite {
        self.panes.get(&pane).and_then(|p| p.profile.clipboard_write).unwrap_or(self.config.terminal.clipboard_write)
    }

    pub(crate) fn program_clipboard_write(&mut self, pane: PaneId, text: String) {
        let allowed = self.clipboard_writes.allowed.contains(&pane);
        match decide(self.clipboard_write_policy(pane), allowed, text.len()) {
            Decision::Write => self.effects.push(Effect::SetClipboard(text)),
            Decision::Drop => {}
            Decision::TooLarge => self.notify_clipboard_too_large(),
            Decision::Ask => {
                if let Some(confirm) = self.paste_confirm.as_mut().filter(|c| c.source.as_ref().is_some_and(|(id, _)| *id == pane)) {
                    let name = confirm.source.take().map(|(_, name)| name).unwrap_or_default();
                    self.ask_clipboard_write(pane, name, text);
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
        if self.paste_editor.is_some() || self.paste_confirm.is_some() || self.clipboard_writes.pending.is_empty() {
            return;
        }
        let (pane, text) = self.clipboard_writes.pending.remove(0);
        let Some(p) = self.panes.get(&pane) else { return self.show_next_clipboard_write() };
        let name = p.name.clone().or_else(|| p.title.clone()).unwrap_or_else(|| p.profile.name.clone());
        self.ask_clipboard_write(pane, name, text);
    }

    pub(crate) fn allow_clipboard_write(&mut self, pane: PaneId, text: String, remember: bool) {
        if remember && self.panes.contains_key(&pane) {
            self.clipboard_writes.allowed.insert(pane);
        }
        self.effects.push(Effect::SetClipboard(text));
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
