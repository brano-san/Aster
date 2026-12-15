use crate::app::App;
use crate::config;
use crate::panes::PaneId;
use aster_gfx::render::{Color, Rect};
use aster_vt::{Scroll, StickyCommand, Terminal};

#[derive(Default)]
pub(crate) struct TextCache {
    pub ticks: crate::search::Projection,
    command_id: Option<u64>,
    source: String,
    pub title: String,
    detail_key: Option<(bool, Option<i32>, u64, &'static str)>,
    pub detail: String,
    link: Option<(String, String)>,
}

impl TextCache {
    fn header(&mut self, sticky: &StickyCommand<'_>, status: Option<i32>) {
        if self.command_id != Some(sticky.id) || self.source != sticky.command {
            self.command_id = Some(sticky.id);
            self.source.clear();
            self.source.push_str(sticky.command);
            self.title = sticky.command.lines().collect::<Vec<_>>().join(" ");
        }
        let ms = sticky.duration_ms;
        let rounded = if ms < 1000 { ms } else { (ms / 100 + u64::from(ms % 100 >= 50)).saturating_mul(100) };
        let duration = if rounded < 60_000 { rounded } else if rounded < 3_600_000 { rounded / 1000 * 1000 } else { rounded / 60_000 * 60_000 };
        let key = (sticky.running, status, duration, crate::i18n::language());
        if self.detail_key != Some(key) {
            let exit = if sticky.running { crate::i18n::t("Running").to_owned() } else {
                crate::i18n::tf("exit code {code}", &[("code", &status.map_or_else(|| "—".into(), |code| code.to_string()))])
            };
            self.detail = format!("{exit} · {}", crate::command_output::duration(ms));
            self.detail_key = Some(key);
        }
    }

    pub fn tooltip(&mut self, target: &str, mask: Option<&crate::secret_mask::Patterns>) -> &str {
        if self.link.as_ref().is_none_or(|(key, _)| key != target) {
            let redacted = mask.map(|patterns| patterns.redact(target));
            self.link = Some((target.to_owned(), crate::links::tooltip(redacted.as_deref().unwrap_or(target))));
        }
        &self.link.as_ref().unwrap().1
    }
}

pub(crate) struct Decorations {
    pub strips: Vec<(Rect, Color)>,
    pub ticks: Option<(Rect, aster_vt::search::Ruler, usize)>,
    pub header: Option<Rect>,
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
    pub fn new(t: &mut Terminal, cfg: &config::Terminal, pane: Rect, grid: Rect, row: f32, scale: f32, cache: &mut TextCache) -> Self {
        let chip = (cfg.new_output_chip && t.has_new_output()).then(|| chip_rect(grid, scale)).flatten();
        if !t.has_command_blocks() { return Self { strips: Vec::new(), ticks: None, header: None, chip }; }
        let mut strips = Vec::new();
        let mut header = None;
        if cfg.command_status_strip || cfg.sticky_command && t.display_offset() > 0 {
            for block in t.visible_command_blocks() {
                if cfg.command_status_strip {
                    strips.push((Rect::new(pane.x, grid.y + block.rows.start as f32 * row, (3.0 * scale).round().max(1.0), block.rows.len() as f32 * row), status_color(block.status)));
                }
                if cfg.sticky_command {
                    if let Some(sticky) = block.sticky {
                        cache.header(&sticky, block.status);
                        header = Some(header_rect(grid, row, scale));
                    }
                }
            }
        }
        let ticks = if cfg.command_status_strip {
            let ruler = crate::search::ruler_track(pane, scale);
            let track = Rect::new(ruler.x - ruler.w, ruler.y, ruler.w, ruler.h);
            t.failure_ruler().map(|index| (track, index, t.history() + t.size().rows))
        } else { None };
        Self { strips, ticks, header, chip }
    }
}

fn uncover_top(t: &mut Terminal, enabled: bool) {
    if enabled && t.display_offset() > 0 && t.display_offset() < t.history()
        && t.visible_command_blocks().iter().any(|block| block.sticky.is_some()) {
        t.scroll(Scroll::Delta(1));
    }
}

pub(crate) fn uncover_match(t: &mut Terminal, enabled: bool) {
    if enabled && t.display_offset() > 0 && t.has_command_blocks() && t.visible_matches().iter().any(|hit| hit.current && hit.line == 0) {
        uncover_top(t, enabled);
    }
}

impl App {
    pub(crate) fn reveal_command_output(&self, pane: PaneId, command: u64) -> bool {
        let Some(terminal) = self.terminal(pane) else { return false };
        let mut t = terminal.lock();
        if !t.reveal_command(command) { return false; }
        uncover_top(&mut t, self.config.terminal.sticky_command);
        true
    }

    pub(crate) fn command_block_click(&mut self, pane: PaneId, rect: Rect, x: f32, y: f32) -> bool {
        let Some(m) = self.metrics else { return false };
        if self.rewind.as_ref().is_some_and(|v| v.pane == pane) { return false; }
        let scale = self.ui();
        let grid = crate::view::pane_inner_with(self.pane_terminal_rect(pane, rect), scale, &self.config.terminal);
        if let Some([_, skip]) = self.nested_chip(pane, grid, m.h, scale).filter(|buttons| buttons.iter().any(|r| r.contains(x, y))) {
            self.choose_nested(pane, skip.contains(x, y));
            return true;
        }
        if self.correction_chip(pane, grid, m.h, scale).is_some_and(|(r, _)| r.contains(x, y)) {
            return self.correction_key(pane, crate::input::Key::Enter);
        }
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
