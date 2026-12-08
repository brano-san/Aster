use crate::app::App;
use crate::config;
use crate::panes::PaneId;
use aster_gfx::render::{Color, Rect};
use aster_vt::{Scroll, StickyCommand, Terminal};

pub(crate) struct Decorations {
    pub strips: Vec<(Rect, Color)>,
    pub ticks: Vec<crate::search::RulerMark>,
    pub header: Option<(Rect, StickyCommand, Option<i32>)>,
    pub chip: Option<Rect>,
}

pub(crate) fn status_color(status: Option<i32>) -> Color {
    match status { Some(0) => Color::rgb(0x43a36b), Some(_) => Color::rgb(0xd9534f), None => Color::rgb(0x858585) }
}

fn header_rect(grid: Rect, row: f32, scale: f32) -> Rect {
    Rect::new(grid.x, grid.y, (grid.w - 8.0 * scale).max(0.0), row.min(grid.h))
}

fn chip_rect(grid: Rect, scale: f32) -> Option<Rect> {
    let w = 116.0 * scale;
    let h = 24.0 * scale;
    (grid.w > w + 16.0 * scale && grid.h > h * 2.0).then(|| Rect::new(grid.right() - w - 10.0 * scale, grid.bottom() - h - 4.0 * scale, w, h).snap())
}

impl Decorations {
    pub fn new(t: &Terminal, cfg: &config::Terminal, pane: Rect, grid: Rect, row: f32, scale: f32) -> Self {
        let mut strips = Vec::new();
        let mut header = None;
        if cfg.command_status_strip || cfg.sticky_command && t.display_offset() > 0 {
            for block in t.visible_command_blocks() {
                if cfg.command_status_strip {
                    strips.push((Rect::new(pane.x, grid.y + block.rows.start as f32 * row, (3.0 * scale).round().max(1.0), block.rows.len() as f32 * row), status_color(block.status)));
                }
                if cfg.sticky_command {
                    if let Some(sticky) = block.sticky { header = Some((header_rect(grid, row, scale), sticky, block.status)); }
                }
            }
        }
        let ticks = if cfg.command_status_strip {
            let ruler = crate::search::ruler_track(pane, scale);
            let track = Rect::new(ruler.x - ruler.w, ruler.y, ruler.w, ruler.h);
            crate::search::ruler_marks(track, &t.failed_command_rows(), None, t.history() + t.size().rows)
        } else { Vec::new() };
        let chip = (cfg.new_output_chip && t.has_new_output()).then(|| chip_rect(grid, scale)).flatten();
        Self { strips, ticks, header, chip }
    }
}

impl App {
    pub(crate) fn command_block_click(&mut self, pane: PaneId, rect: Rect, x: f32, y: f32) -> bool {
        let Some(m) = self.metrics else { return false };
        if self.rewind.as_ref().is_some_and(|v| v.pane == pane) { return false; }
        let scale = self.ui();
        let grid = crate::view::pane_inner_with(self.pane_terminal_rect(pane, rect), scale, &self.config.terminal);
        let Some(terminal) = self.terminal(pane) else { return false };
        let mut t = terminal.lock();
        if self.config.terminal.new_output_chip && chip_rect(grid, scale).is_some_and(|r| r.contains(x, y)) && t.has_new_output() {
            t.scroll(Scroll::Bottom);
        } else if self.config.terminal.sticky_command && header_rect(grid, m.h, scale).contains(x, y) && t.display_offset() > 0 {
            let Some(sticky) = t.visible_command_blocks().into_iter().find_map(|b| b.sticky) else { return false };
            let delta = sticky.prompt_offset as i32 - t.display_offset() as i32;
            t.scroll(Scroll::Delta(delta));
        } else { return false; }
        drop(t);
        self.dirty = true;
        true
    }
}

#[cfg(test)]
#[path = "../test/command_blocks.rs"]
mod tests;
