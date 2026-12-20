use crate::app::App;
use crate::panes::PaneId;
use std::time::Duration;

impl App {
    pub(crate) fn toggle_read_only(&mut self) {
        let Some(id) = self.focused_pane() else { return };
        let Some(p) = self.panes.get_mut(&id).filter(|p| !p.profile.viewer) else { return };
        p.read_only = !p.read_only;
        if p.read_only {
            p.queued.clear();
            p.queued_inputs.clear();
            p.paste_progress.clear();
            p.correction = None;
            p.status.nested = None;
            self.effects.push(crate::app::Effect::DiscardPendingInput(id));
        }
        self.dirty = true;
    }

    pub(crate) fn is_read_only(&self, id: PaneId) -> bool {
        self.panes.get(&id).is_some_and(|p| p.read_only)
    }

    pub(crate) fn input_blocked(&mut self, id: PaneId) -> bool {
        if !self.is_read_only(id) { return false; }
        let now = self.clock();
        if self.blocked_input_at.is_none_or(|last| now.saturating_duration_since(last) >= Duration::from_secs(3)) {
            self.blocked_input_at = Some(now);
            self.output_notice(crate::i18n::t("This pane is read-only"));
        }
        true
    }
}

#[cfg(test)]
#[path = "../test/read_only.rs"]
mod tests;
