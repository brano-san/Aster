use crate::app::App;
use crate::panes::PaneId;
use aster_gfx::render::Rect;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Floating {
    pub pane: PaneId,
    pub visible: bool,
}

pub(crate) fn floating_rect(content: Rect, s: f32) -> Rect {
    let w = (content.w * 0.72).max((360.0 * s).min(content.w)).min(content.w);
    let h = (content.h * 0.66).max((220.0 * s).min(content.h)).min(content.h);
    Rect::new(content.x + (content.w - w) / 2.0, content.y + (content.h - h) / 3.0, w, h).snap()
}

impl App {
    pub(crate) fn visible_floating(&self) -> Option<PaneId> {
        self.floating.filter(|f| f.visible && self.panes.contains_key(&f.pane)).map(|f| f.pane)
    }

    pub(crate) fn toggle_floating(&mut self) {
        self.dirty = true;
        match self.floating {
            Some(floating) if self.panes.contains_key(&floating.pane) => {
                self.floating = Some(Floating { visible: !floating.visible, ..floating });
                self.reset_blink();
            }
            _ => {
                let Some(profile) = self.default_profile() else { return };
                let effective = crate::profile::effective(&profile, &self.config);
                let (cwd, lookup) = if effective.cwd.is_some() { (None, None) } else { self.inherited_folder(&effective) };
                let pane = self.new_pane_in(profile, cwd);
                self.panes.get_mut(&pane).unwrap().folder.inherited = lookup;
                self.floating = Some(Floating { pane, visible: true });
            }
        }
    }

    pub(crate) fn hide_floating(&mut self) {
        if let Some(floating) = self.floating.as_mut().filter(|f| f.visible) {
            floating.visible = false;
            self.dirty = true;
        }
    }

    pub(crate) fn close_floating_pane(&mut self, pane: PaneId) -> bool {
        if self.floating.is_none_or(|f| f.pane != pane) {
            return false;
        }
        self.floating = None;
        self.release_pane(pane);
        self.dirty = true;
        true
    }
}

#[cfg(test)]
#[path = "../test/floating.rs"]
mod tests;
