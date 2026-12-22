use crate::app::{App, Drag};
use crate::panes::PaneId;
use aster_vt::{Scroll, TermMode, Terminal};
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(50);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SelectionScroll {
    pointer: (f32, f32),
    pub(crate) deadline: Instant,
}

fn lines_per_tick(distance_px: f32, line_h: f32) -> i32 {
    if !distance_px.is_finite() || !line_h.is_finite() || line_h <= 0.0 || distance_px == 0.0 {
        return 0;
    }
    (distance_px / line_h).abs().ceil().clamp(1.0, 20.0).copysign(distance_px) as i32
}

fn can_scroll(terminal: &Terminal, delta: i32) -> bool {
    let offset = terminal.display_offset();
    ((delta > 0 && offset < terminal.history()) || (delta < 0 && offset > 0))
        && !terminal.mode().contains(TermMode::ALT_SCREEN)
}

impl App {
    pub(crate) fn move_selection(&mut self, pane: PaneId, x: f32, y: f32) {
        let pointer = (x, y);
        let active = self.update_drag_selection(pane, pointer, false);
        let now = self.clock();
        if let Drag::Select { scroll, .. } = &mut self.drag {
            *scroll = active.then(|| SelectionScroll { pointer, deadline: scroll.map_or(now + TICK, |s| s.deadline) });
        }
        if active {
            self.schedule_timer();
        }
    }

    pub(crate) fn selection_scroll_deadline(&self) -> Option<Instant> {
        match self.drag {
            Drag::Select { scroll: Some(scroll), .. } => Some(scroll.deadline),
            _ => None,
        }
    }

    pub(crate) fn tick_selection_scroll(&mut self, now: Instant) {
        let Drag::Select { pane, scroll: Some(scroll), .. } = self.drag else { return };
        if now < scroll.deadline { return; }
        let active = self.update_drag_selection(pane, scroll.pointer, true);
        if let Drag::Select { scroll: next, .. } = &mut self.drag {
            *next = active.then_some(SelectionScroll { deadline: now + TICK, ..scroll });
        }
    }

    fn update_drag_selection(&mut self, pane: PaneId, (x, y): (f32, f32), tick: bool) -> bool {
        if self.visible_floating() != Some(pane) && self.tabs.get(self.active).is_none_or(|tab| !tab.root.contains(pane) || tab.zoomed.is_some_and(|id| id != pane)) {
            return false;
        }
        let Some(&(_, rect)) = self.layout.panes.iter().find(|(id, _)| *id == pane) else { return false };
        let Some(state) = self.panes.get(&pane) else { return false };
        let distance = if y < rect.y { y - rect.y } else { (y - rect.bottom()).max(0.0) };
        let delta = self.metrics.map_or(0, |m| -lines_per_tick(distance, m.h));
        let (line, col, side) = self.cell_at(pane, rect, x, y);
        let mut terminal = state.terminal.lock();
        if tick {
            if !can_scroll(&terminal, delta) { return false; }
            terminal.scroll(Scroll::Delta(delta));
        }
        let line = match delta.cmp(&0) {
            std::cmp::Ordering::Greater => 0,
            std::cmp::Ordering::Less => terminal.size().rows - 1,
            std::cmp::Ordering::Equal => line,
        };
        let point = terminal.viewport_point(line, col);
        terminal.update_selection(point, side);
        self.dirty = true;
        can_scroll(&terminal, delta)
    }
}

#[cfg(test)]
#[path = "../test/selection_scroll.rs"]
mod tests;
