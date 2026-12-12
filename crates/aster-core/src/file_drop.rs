use crate::app::{dropped_text, App, Effect};
use crate::i18n::{tf, tn};
use crate::panes::PaneId;
use crate::app::PaneTransfer;
use aster_gfx::render::Rect;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Insert { pane: PaneId, count: usize },
    Upload { dir: String, count: usize },
    Send { pane: PaneId, count: usize },
}

impl Action {
    pub(crate) fn label(&self) -> String {
        match self {
            Self::Insert { count, .. } => tn("Insert path|Insert {n} paths", *count as u64),
            Self::Upload { dir, .. } => tf("Upload to {dir}", &[("dir", dir)]),
            Self::Send { count, .. } => tn("Send file|Send {n} files", *count as u64),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Hint {
    pub area: Rect,
    pub action: Action,
    pub x: f32,
    pub y: f32,
}

impl App {
    pub(crate) fn insert_dropped_paths(&mut self, pane: PaneId, paths: &[String]) {
        if self.input_blocked(pane) { return; }
        if let Some(p) = self.panes.get(&pane) {
            let text = dropped_text(&p.profile, paths);
            if text.chars().any(crate::keys::paste_control) {
                self.ask_paste_for(text, crate::paste::PasteReason::Controls, vec![pane], true);
            } else {
                self.send_paste(pane, &text, 0, 0);
            }
        }
    }

    fn drop_blocked(&self) -> bool {
        self.quick_selection.is_some() || self.overlay.as_ref().is_some_and(|o| o.kind.has_detail_rows()) || self.global_transfers_open() || self.settings.is_some()
    }

    pub(crate) fn drop_target(&self, x: f32, y: f32, count: usize) -> Option<(Rect, Action)> {
        if count == 0 || self.drop_blocked() || !self.chrome.content.contains(x, y) {
            return None;
        }
        if let Some(page) = &self.files {
            return Some((self.chrome.content, Action::Upload { dir: page.path.clone(), count }));
        }
        let (pane, rect) = self.pane_at(x, y)?;
        if self.pane_header(pane, rect).contains(x, y) {
            return None;
        }
        if matches!(self.transfer(pane), PaneTransfer::DebugPath { .. }) { return None; }
        if self.offers.contains_key(&pane) && self.transfer(pane) == PaneTransfer::AwaitingFiles {
            return Some((rect, Action::Send { pane, count }));
        }
        self.panes.get(&pane).filter(|p| p.exited.is_none())?;
        Some((rect, Action::Insert { pane, count }))
    }

    pub(crate) fn file_drag_over(&mut self, x: f32, y: f32, count: usize) {
        let hint = self.drop_target(x, y, count).map(|(area, action)| Hint { area, action, x, y });
        if hint != self.drop_hint {
            self.drop_hint = hint;
            self.dirty = true;
        }
    }

    pub(crate) fn file_drag_leave(&mut self) {
        if self.drop_hint.take().is_some() {
            self.dirty = true;
        }
    }

    pub(crate) fn files_dropped_at(&mut self, x: f32, y: f32, paths: Vec<String>) {
        self.file_drag_leave();
        let Some((_, action)) = self.drop_target(x, y, paths.len()) else { return };
        if let Action::Send { pane, .. } | Action::Insert { pane, .. } = action {
            if self.input_blocked(pane) { return; }
        }
        match action {
            Action::Upload { .. } => self.files_dropped(paths),
            Action::Send { pane, .. } => {
                self.focus_pane(pane);
                self.effects.push(Effect::SendFiles { pane, files: paths.into_iter().map(std::path::PathBuf::from).collect() });
            }
            Action::Insert { pane, .. } => {
                self.focus_pane(pane);
                self.insert_dropped_paths(pane, &paths);
            }
        }
        self.dirty = true;
    }
}

#[cfg(test)]
#[path = "../test/file_drop.rs"]
mod tests;
