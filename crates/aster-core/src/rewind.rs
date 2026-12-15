use crate::{app::{App, Effect, Shared, TOAST}, i18n::t, input::{Event, Key}, panes::PaneId};
use std::{sync::Arc, time::Instant};

pub(crate) struct View { pub pane: PaneId, pub stamp: Instant, epoch: Instant, pub screen: Shared, pub highlights: crate::highlights::Cache }

impl App {
    pub(crate) fn open_rewind(&mut self) {
        let Some(pane) = self.focused_pane() else { return };
        let Some(terminal) = self.terminal(pane).cloned() else { return };
        let mut vt = terminal.lock();
        vt.sample_rewind(Instant::now());
        if let Some((stamp, screen)) = vt.rewind_frame(None, 0) {
            self.rewind = Some(View { pane, stamp, epoch: vt.rewind_epoch().unwrap(), screen: Arc::new(aster_vt::FairMutex::new(screen)), highlights: Default::default() });
        } else { self.toast(t("No alternate screen snapshots").into(), TOAST); }
        self.dirty = true;
    }

    pub(crate) fn check_rewind(&mut self) {
        let Some(view) = &self.rewind else { return };
        if Some(view.pane) != self.focused_pane() || self.terminal(view.pane).and_then(|vt| vt.lock().rewind_epoch()) != Some(view.epoch) {
            self.rewind = None;
            self.dirty = true;
        }
    }

    pub(crate) fn rewind_event(&mut self, event: &Event) -> bool {
        self.check_rewind();
        let Some(view) = &self.rewind else { return false };
        match event {
            Event::Key { key, mods, pressed: true } => match key {
                Key::Escape => { self.rewind = None; self.swallow_control = true; }
                Key::Left | Key::Right => {
                    if let Some((stamp, screen)) = self.terminal(view.pane).and_then(|t| t.lock().rewind_frame(Some(view.stamp), if *key == Key::Left { -1 } else { 1 })) {
                        self.rewind = Some(View { pane: view.pane, stamp, epoch: view.epoch, screen: Arc::new(aster_vt::FairMutex::new(screen)), highlights: Default::default() });
                    }
                }
                Key::Char('C') if mods.ctrl => {
                    let text = view.screen.lock().screen_text();
                    self.push(Effect::SetClipboard(self.redact_output(text)));
                    self.swallow_control = true;
                }
                _ => {}
            },
            Event::Key { .. } | Event::Char(_) | Event::AltChar(_) | Event::Pasted(_) | Event::Preedit(_) | Event::MouseDown { .. }
                | Event::MouseUp { .. } | Event::Wheel { .. } | Event::PreciseWheel { .. } | Event::DroppedFiles(_) | Event::FilesDropped { .. } => {}
            _ => return false,
        }
        self.dirty = true;
        true
    }
}

#[cfg(test)]
#[path = "../test/rewind.rs"]
mod tests;
