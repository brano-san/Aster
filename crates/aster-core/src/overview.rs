use crate::app::App;
use crate::input::{Event, Key, MouseButton};
use crate::panes::PaneId;
use aster_gfx::render::Rect;

pub(crate) struct Card {
    pub pane: PaneId,
    tab: u64,
    pub title: String,
    pub rect: Rect,
}

pub(crate) fn preview_scale(area: Rect, source: Rect) -> f32 {
    (area.w / source.w).min(area.h / source.h).clamp(0.0, 0.78)
}

pub(crate) fn preview_origin(area: Rect, grid: Rect, scale: f32) -> (f32, f32) {
    (area.x - grid.x * scale, area.y - grid.y * scale)
}

impl App {
    pub(crate) fn overview_cards(&self) -> (usize, Vec<Card>) {
        let panes: Vec<_> = self.tabs.iter().flat_map(|tab| tab.root.panes().into_iter().map(move |pane| (tab, pane))).collect();
        let (w, h) = self.size;
        let columns = ((panes.len() as f32 * w / h.max(1.0) / 1.6).sqrt().ceil() as usize).clamp(1, panes.len().max(1));
        let rows = panes.len().div_ceil(columns).max(1);
        let (cw, ch) = (w / columns as f32, h / rows as f32);
        let pad = (8.0 * self.ui()).min(cw * 0.1).min(ch * 0.1);
        let margin = (cw * 0.055).max(pad);
        let card_w = (cw - margin * 2.0).min(w * 0.45);
        let card_h = (ch - pad * 2.0).min(card_w * 0.78 + 32.0 * self.ui());
        let cards = panes.into_iter().enumerate().map(|(i, (tab, pane))| {
            let rect = Rect::new((i % columns) as f32 * cw + (cw - card_w) * 0.5, (i / columns) as f32 * ch + (ch - card_h) * 0.5, card_w, card_h);
            let mut title = self.title_for_tab(tab);
            if let Some(p) = self.panes.get(&pane) {
                let name = p.name.as_ref().or(p.title.as_ref()).unwrap_or(&p.profile.name);
                if *name != title { title = format!("{title} · {name}"); }
            }
            Card { pane, tab: tab.key, title, rect }
        }).collect();
        (columns, cards)
    }

    pub(crate) fn open_overview(&mut self) {
        self.overview = self.focused_pane().or_else(|| self.overview_cards().1.first().map(|c| c.pane));
        self.dirty = true;
    }

    pub(crate) fn open_overview_card(&mut self, card: &Card) {
        self.overview = None;
        self.show_tab_by_key(card.tab);
        self.focus_pane(card.pane);
    }

    pub(crate) fn overview_event(&mut self, event: &Event) -> bool {
        let Some(selected) = self.overview else { return false };
        match event {
            Event::Key { pressed: true, key, .. } => {
                let (columns, cards) = self.overview_cards();
                let ix = cards.iter().position(|c| c.pane == selected).unwrap_or(0);
                match key {
                    Key::Escape => { self.overview = None; self.swallow_control = true; }
                    Key::Enter => {
                        self.overview = None;
                        if let Some(card) = cards.get(ix) { self.open_overview_card(card); }
                        self.swallow_control = true;
                    }
                    _ => {
                        let at = match key { Key::Left => ix.saturating_sub(1), Key::Right => ix + 1,
                            Key::Up => ix.saturating_sub(columns), Key::Down => ix + columns, _ => return true };
                        self.overview = cards.get(at.min(cards.len().saturating_sub(1))).map(|c| c.pane);
                    }
                }
            }
            Event::MouseDown { x, y, button: MouseButton::Left, .. } => {
                if let Some(card) = self.overview_cards().1.iter().find(|c| c.rect.contains(*x, *y)) { self.overview = Some(card.pane); }
            }
            Event::MouseMove { x, y } => { self.mouse = (*x, *y); return true; }
            Event::Char(_) | Event::AltChar(_) | Event::Preedit(_) | Event::Pasted(_) | Event::Key { .. } | Event::MouseUp { .. }
                | Event::MouseDown { .. } | Event::Wheel { .. } | Event::PreciseWheel { .. } | Event::DroppedFiles(_) | Event::FilesDropped { .. } => {}
            _ => return false,
        }
        self.dirty = true;
        true
    }
}
