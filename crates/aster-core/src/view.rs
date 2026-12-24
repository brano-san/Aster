use crate::pointer::Owner;
use crate::app::{App, Drag, Effect, Metrics};
use crate::i18n::{t, tf};
use crate::busy::Busy;
use crate::layers::Layer;
use crate::motion::POP;
use crate::panes::PaneId;
use crate::primary_selection::{Field, FieldLayout};
use crate::theme::color;
use aster_gfx::render::{Color, Rect};
use aster_gfx::text::{FontFamily, FontStyle, Gfx, TextBackend};
use aster_vt::{CursorShape, Flags, ProgramState, Rgb, Size};
use std::time::Instant;

pub use crate::tabs::{bare_chrome, chrome, Chrome, TabSlot, TAB_H};

mod search;
mod overlay;
mod notices;
mod ssh;
mod dialogs;
mod files;
mod tab_bar;
mod sidebar;
mod profiles;
mod settings;
pub use overlay::{OverlayGeometry, overlay_geometry, overlay_hit};
pub(crate) use overlay::{output_filter_buttons, presented_overlay};
pub use notices::hint_height;
fn display_prefix(text: &str, columns: usize) -> std::borrow::Cow<'_, str> {
    let limit = columns.saturating_mul(3);
    if let Some((at, _)) = text.char_indices().nth(limit) {
        return std::borrow::Cow::Owned(format!("{}…", &text[..at]));
    }
    std::borrow::Cow::Borrowed(text)
}

#[cfg(test)]
thread_local! { static BACKGROUND_LAYOUTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

const HIDDEN_CACHE_LIFETIME: std::time::Duration = std::time::Duration::from_secs(30);
const G_CLOSE: &str = "\u{E8BB}";
const G_PLUS: &str = "\u{E710}";

#[derive(Clone, Copy, PartialEq)]
struct RunPaint {
    blend: aster_gfx::text_blend::TextBlend,
    font: FontStyle,
    ink: Color,
    background: Rgb,
    flags: Flags,
    selected: bool,
    cursor: bool,
}

#[derive(Default)]
pub(crate) struct CellRun {
    text: String,
    origins: Vec<(usize, f32)>,
    paint: Option<RunPaint>,
    next_x: f32,
    baseline: f32,
}

impl CellRun {
    fn recycle(&mut self) {
        if self.text.capacity() + self.origins.capacity() * std::mem::size_of::<(usize, f32)>() > 64 * 1024 {
            *self = Self::default();
        }
    }

    #[cfg(test)]
    pub(crate) fn buffers(&self) -> (*const u8, *const (usize, f32), usize) {
        (self.text.as_ptr(), self.origins.as_ptr(), self.origins.capacity())
    }

    fn append<B: TextBackend>(&mut self, g: &mut Gfx<B>, (c, marks): (char, &[char]), x: f32, baseline: f32, width: f32, paint: RunPaint) {
        if !paint.font.ligatures && marks.is_empty() {
            let start = g.dl.instances.len();
            g.cell(x, baseline, c, paint.font, paint.ink);
            paint.blend.apply(&mut g.dl.instances[start..], rgb(paint.background));
            return;
        }
        if self.paint != Some(paint) || self.baseline != baseline || self.next_x != x {
            self.flush(g);
        }
        self.paint = Some(paint);
        self.next_x = x + width;
        self.baseline = baseline;
        self.origins.push((self.text.len(), x));
        self.text.push(c);
        self.text.extend(marks);
        if !paint.font.ligatures {
            self.flush(g);
        }
    }

    fn flush<B: TextBackend>(&mut self, g: &mut Gfx<B>) {
        if let Some(paint) = self.paint.take() {
            let start = g.dl.instances.len();
            g.cell_run(&self.text, &self.origins, self.baseline, paint.font, paint.ink);
            paint.blend.apply(&mut g.dl.instances[start..], rgb(paint.background));
            self.text.clear();
            self.origins.clear();
        }
    }
}


pub fn pane_inner_with(r: Rect, s: f32, terminal: &crate::config::Terminal) -> Rect {
    let pad = |value: f32| (value.clamp(0.0, 64.0) * s).round();
    let left = pad(terminal.padding_left).min(r.w);
    let top = pad(terminal.padding_top).min(r.h);
    Rect::new(r.x + left, r.y + top, (r.w - left - pad(terminal.padding_right)).max(0.0), (r.h - top - pad(terminal.padding_bottom)).max(0.0))
}

fn rgb(c: Rgb) -> Color {
    color(c)
}

fn spinner(dl: &mut aster_gfx::render::DrawList, area: Rect, phase: f32, scale: f32, ink: Color) {
    let (x, y) = ((area.x + area.w / 2.0).round(), (area.y + area.h / 2.0).round());
    let radius = area.w.min(area.h).min(14.0 * scale) * 0.35;
    let start = std::f32::consts::TAU * (phase - 0.25);
    let points: [(f32, f32); 17] = std::array::from_fn(|i| {
        let (sin, cos) = (start + i as f32 / 16.0 * 1.5 * std::f32::consts::PI).sin_cos();
        (x + radius * cos, y + radius * sin)
    });
    dl.polyline(&points, (1.6 * scale).max(1.0), ink);
}

fn draw_busy_spinner(dl: &mut aster_gfx::render::DrawList, busy: &mut Busy, area: Rect, scale: f32, ink: Color) {
    if area.w.min(area.h) >= 8.0 * scale {
        spinner(dl, area, busy.phase(), scale, ink);
    }
}

fn draw_program_state(dl: &mut aster_gfx::render::DrawList, busy: &mut Busy, state: ProgramState, area: Rect, s: f32, accent: Color) {
    let x = area.x + area.w * 0.5;
    let y = area.y + area.h * 0.5;
    let stroke = (1.7 * s).max(1.0);
    match state {
        ProgramState::Working => draw_busy_spinner(dl, busy, area, s, accent),
        ProgramState::Waiting => dl.circle(Rect::new(x - 3.0*s, y - 3.0*s, 6.0*s, 6.0*s), Color::rgb(0xe0823d)),
        ProgramState::Done => dl.polyline(&[(x-5.0*s, y), (x-1.5*s, y+3.0*s), (x+5.0*s, y-4.0*s)], stroke, Color::rgb(0x43a36b)),
        ProgramState::Error => {
            let ink = Color::rgb(0xd9534f);
            dl.polyline(&[(x-3.5*s, y-3.5*s), (x+3.5*s, y+3.5*s)], stroke, ink);
            dl.polyline(&[(x-3.5*s, y+3.5*s), (x+3.5*s, y-3.5*s)], stroke, ink);
        }
    }
}

fn baseline<B: TextBackend>(g: &mut Gfx<B>, r: Rect, style: FontStyle) -> f32 {
    let m = g.metrics(style);
    (r.y + (r.h + m.ascent - m.descent) / 2.0).round()
}

pub(crate) fn wrapped_info<B: TextBackend>(g: &mut Gfx<B>, text: &str, style: FontStyle, width: f32) -> Vec<String> {
    #[cfg(test)]
    crate::settings::record_list_work(0, 1);
    let mut lines = Vec::new();
    for mut line in text.lines() {
        while !line.is_empty() {
            let mut limit = 64usize;
            let prefix = loop {
                let mut at = limit.min(line.len());
                while !line.is_char_boundary(at) { at -= 1; }
                let prefix = &line[..at];
                if prefix.len() == line.len() || g.measure(prefix, style) > width { break prefix; }
                limit = limit.saturating_mul(2);
            };
            if g.measure(prefix, style) <= width { break; }
            let mut end = g.hit(prefix, style, width);
            if end > 0 && g.measure(&line[..end], style) > width {
                end = line[..end].char_indices().next_back().map_or(0, |(at, _)| at);
            }
            if end == 0 {
                end = line.chars().next().map_or(0, char::len_utf8);
            }
            let head = &line[..end];
            let split = head.rfind([' ', '/', '\\']).map_or(end, |at| at + 1);
            lines.push(line[..split].to_owned());
            line = &line[split..];
        }
        if !line.is_empty() {
            lines.push(line.to_owned());
        }
    }
    lines
}

fn color_field<B: TextBackend>(g: &mut Gfx<B>, rect: Rect, text: &str, theme: crate::theme::Theme, s: f32) -> Rect {
    let size = (16.0 * s).round().min(rect.w);
    let chip = Rect::new(rect.x, rect.y + (rect.h - size) / 2.0, size, size);
    if let Some(color) = crate::settings::color_value(text) {
        g.dl.round_rect(chip, color, 3.0 * s);
    }
    g.dl.outline(chip, theme.overlay_border, 3.0 * s, 1.0);
    let offset = (size + 8.0 * s).min(rect.w);
    Rect::new(rect.x + offset, rect.y, rect.w - offset, rect.h)
}

fn centered<B: TextBackend>(g: &mut Gfx<B>, r: Rect, text: &str, style: FontStyle, c: Color) {
    let w = g.measure(text, style).min(r.w);
    let y = baseline(g, r, style);
    g.text((r.x + (r.w - w) / 2.0).round(), y, text, style, c, r.w);
}

fn contrasted(memo: &mut Option<(Rgb, Rgb, Rgb)>, fg: Rgb, bg: Rgb, ratio: f32) -> Rgb {
    if ratio <= 1.0 {
        return fg;
    }
    match *memo {
        Some((f, b, ink)) if f == fg && b == bg => ink,
        _ => {
            let ink = crate::theme::ensure_contrast(fg, bg, ratio);
            *memo = Some((fg, bg, ink));
            ink
        }
    }
}


fn tab_badge_style(s: f32) -> FontStyle {
    FontStyle::new(FontFamily::Ui, (8.5 * s).round(), true)
}

fn stack_title_start<B: TextBackend>(g: &mut Gfx<B>, area: Rect, profile: &crate::profile::Profile, s: f32) -> f32 {
    let (badge, tint) = crate::picker::badge(profile);
    let mark = Rect::new(area.x + 7.0 * s, area.y + (area.h - 16.0 * s) * 0.5, (g.measure(&badge, tab_badge_style(s)) + 8.0 * s).round(), 16.0 * s);
    draw_tab_badge(g, mark, &badge, tint, s);
    mark.right() + 8.0 * s
}

fn draw_tab_badge<B: TextBackend>(g: &mut Gfx<B>, r: Rect, label: &str, tint: u32, s: f32) {
    g.dl.round_rect(r, Color::rgb(tint), (3.0 * s).round());
    centered(g, r, label, tab_badge_style(s), Color::rgb(0xFFFFFF));
}

impl App {
    fn metrics_for<B: TextBackend>(&self, g: &mut Gfx<B>) -> Metrics {
        let px = ((self.config.terminal.font_size + self.zoom).clamp(6.0, 48.0) * self.scale).round();
        let style = FontStyle::new(FontFamily::Mono, px, false);
        let fm = g.metrics(style);
        let adv = g.measure("M", style);
        let pad = self.config.terminal.line_padding * self.scale;
        let h = (fm.ascent + fm.descent + pad).round().max(1.0);
        let baseline = (fm.ascent + pad / 2.0).round();
        Metrics { w: adv.round().max(1.0), h, baseline, px }
    }

    pub fn initial_client_size<B: TextBackend>(&self, g: &mut Gfx<B>) -> Option<(u32, u32)> {
        let window = self.config.window;
        if window.columns == 0 && window.rows == 0 { return None; }
        let terminal = &self.config.terminal;
        g.set_terminal_plan(&self.font_plan);
        g.set_mono_font(&terminal.font, [terminal.font_weight, terminal.font_weight_bold]);
        let m = self.metrics_for(g);
        let content = self.tab_chrome().content;
        let pane = self.focused_pane().map_or(content, |id| self.pane_terminal_rect(id, content));
        let inner = pane_inner_with(pane, self.ui(), terminal);
        let pixels = |count: u16, cell: f32, outer: f32, grid: f32| {
            if count == 0 { outer as u32 } else { (outer - grid + f32::from(count)*cell).ceil().clamp(1.0, 16384.0) as u32 }
        };
        Some((pixels(window.columns.min(1000), m.w, self.size.0, inner.w), pixels(window.rows.min(500), m.h, self.size.1, inner.h)))
    }

    pub fn frame<B: TextBackend>(&mut self, g: &mut Gfx<B>, maximized: bool) {
        self.frame_at(g, maximized, self.clock());
    }

    pub(crate) fn frame_at<B: TextBackend>(&mut self, g: &mut Gfx<B>, maximized: bool, now: std::time::Instant) {
        self.text_caret.set(None);
        self.draw_frame(g, maximized, now);
        if let Some(caret) = self.text_caret.take() { self.set_ime_area(caret); }
    }

    fn draw_frame<B: TextBackend>(&mut self, g: &mut Gfx<B>, maximized: bool, now: std::time::Instant) {
        self.clear_stale_preview();
        self.motion = false;
        self.mask_pending = false;
        self.release_hidden_caches(now);
        self.image_deadline = None;
        self.primary.layout.get_mut().clear();
        self.primary.windows.get_mut().begin_frame();
        self.check_rewind();
        self.update_announcer(now);
        self.bind_restored_file_connections();
        if self.focused {
            if let Some(p) = self.focused_pane().and_then(|id| self.panes.get_mut(&id)) {
                p.status.clear_focus();
                if p.status.state == Some(ProgramState::Done) {
                    let mut terminal = p.terminal.lock();
                    terminal.acknowledge_done();
                    p.status.state = terminal.program_state();
                }
            }
        }
        for key in self.released_viewer_images.drain(..) { g.remove_image(key); }
        self.file_viewers.retain(|pane, _| {
            let keep = self.panes.get(pane).is_some_and(|p| p.profile.viewer);
            if !keep { g.remove_image(crate::file_viewer::Viewer::image_key(*pane)); }
            keep
        });
        self.pane_search.ruler = None;
        self.prompt_pending_serial();
        self.resume_prompts();
        self.advance_groups();
        self.sync_pointer_layer();
        let terminal = &self.config.terminal;
        g.set_terminal_plan(&self.font_plan);
        g.set_mono_font(&terminal.font, [terminal.font_weight, terminal.font_weight_bold]);
        g.set_fallback_family(&self.config.terminal.fallback_font);
        g.set_ui_family(&self.config.appearance.ui_font);
        let m = self.metrics_for(g);
        self.metrics = Some(m);
        let s = self.ui();
        self.refresh_chrome();
        self.prepare_background_tabs(m);
        if let Some(tab) = self.tabs.get_mut(self.active) { tab.root.reveal_stack(tab.focus); }
        let indicators = self.tab_frame(self.active);
        let progress = indicators.progress;
        if progress != self.shown_progress {
            self.shown_progress = progress;
            self.effects.push(Effect::Progress(progress));
        }
        let theme = self.theme;
        g.begin(Color::rgba(0));
        self.layers.begin(g.atlas_generation(), now, self.animations());
        self.busy.begin(now, self.animations());
        g.retain_instances(self.layers.retained());
        let background = self.background.bitmap.as_ref().filter(|_| {
            self.config.appearance.background_image_opacity > 0.0 && self.focused_pane().is_some_and(|pane| self.panes.contains_key(&pane))
        });
        g.streamed_background_image(background.map(|bitmap| (self.background.revision, bitmap.size, bitmap.rgba.as_slice())));
        if !self.tab_bar_hidden() {
            g.dl.rect(self.chrome.tab_bar, theme.chrome);
            if self.chrome.caption != self.chrome.tab_bar {
                g.dl.rect(self.chrome.caption, theme.chrome);
            }
            self.draw_tab_bar(g, maximized, now, indicators);
            self.draw_table_chip(g, self.chrome.key_chip);
        } else {
            self.hover_state.tabs = Default::default();
            self.hover_state.window = Default::default();
            self.tab_strip = Default::default();
        }
        let content = self.chrome.content;
        g.dl.rect(content, theme.background);
        let sidebar = self.sidebar_geometry().map(|geo| (geo.rect.w, geo.rect));
        let slide_sidebar = self.animations() && !matches!(self.drag, Drag::SidebarResize { .. });
        let sidebar_width = self.panel_motion.sidebar.update(sidebar, slide_sidebar, now, &mut self.motion);
        let sidebar_gap = if sidebar_width < self.chrome.profile_sidebar.w { self.chrome.profile_sidebar.w } else { 0.0 };
        let closing_sidebar_right = if sidebar.is_none() && sidebar_width > 0.0 {
            content.x + self.panel_motion.sidebar.content.map_or(0.0, |(full, _)| full)
        } else {
            content.x
        };
        if sidebar_gap > 0.0 {
            g.dl.rect(self.chrome.profile_sidebar, theme.background);
        }
        let tab = self.tabs.get(self.active);
        let animate_panes = self.animations() && !matches!(self.drag, Drag::Splitter { .. } | Drag::SidebarResize { .. });
        self.motion |= self.pane_motion.update(tab, content, s, &mut self.layout, animate_panes, now);
        let floating = self.visible_floating();
        if let Some(pane) = floating {
            self.layout.panes.push((pane, crate::floating::floating_rect(content, s)));
        }
        let focus = self.focused_pane();
        self.frame_cells.select(focus.filter(|id| self.overview.is_none() && !self.layout.headers.contains(id)
            && self.layout.panes.iter().any(|(pane, _)| pane == id)));
        let split = self.layout.panes.len() > 1;
        let show_pane_busy = self.settings.is_none() && self.files.is_none()
            && self.vault_prompt.as_ref().is_none_or(|dialog| dialog.kind != crate::vault_settings::DialogKind::Startup);
        let covered_by_overview = self.overview.is_some() && theme.chrome.0 >> 24 == 255 && !self.tabs.is_empty();
        let previous_blink = self.blink_pane.take();
        let blink = if previous_blink == focus { self.cursor_blink(now) } else { (1.0, false) };
        self.panel_motion.headers.retain(|id, _| self.panes.contains_key(id));
        let mut header = 0;
        for index in 0..self.layout.panes.len() {
            let pane = self.layout.panes[index];
            let (id, rect) = &pane;
            let visual = if floating == Some(*id) {
                let radius = (8.0 * s).round();
                let line = (1.0 * s).round().max(1.0);
                g.dl.rect(content, theme.shadow.alpha(0x50));
                g.dl.shadow(Rect::new(rect.x, rect.y + 6.0 * s, rect.w, rect.h), theme.shadow, radius, (22.0 * s).round());
                g.dl.outline(Rect::new(rect.x - line, rect.y - line, rect.w + 2.0 * line, rect.h + 2.0 * line), theme.overlay_border, 0.0, line);
                g.dl.rect(*rect, theme.background);
                *rect
            } else {
                self.pane_motion.pane(*id, now)
            };
            if self.layout.headers.get(header) == Some(id) {
                header += 1;
                if let Some(size) = self.panes.get(id).filter(|p| p.pending.is_some()).map(|p| p.size) { self.prepare_pane(*id, size, m); }
                continue;
            }
            let pane_from = g.dl.instances.len();
            let previous = self.resizing.then(|| self.panes.get(id).filter(|p| p.pending.is_none()).map(|p| p.size)).flatten();
            let gap = if rect.x == content.x { sidebar_gap } else { 0.0 };
            if !covered_by_overview {
                self.draw_pane(g, *id, (*rect, visual), focus == Some(*id), (m, gap, closing_sidebar_right), blink);
            }
            if split && focus != Some(*id) {
                g.dl.rect(visual, theme.dim);
            }
            if self.config.window.resize_overlay == crate::config::ResizeOverlay::On {
                if let Some(pane) = self.panes.get_mut(id) {
                    if previous.is_some_and(|size| size != pane.size) { pane.resize_until = Some(now + std::time::Duration::from_secs(1)); }
                    if pane.resize_until.is_some_and(|end| now < end) {
                        let size = pane.size;
                        self.draw_resize_overlay(g, visual, size);
                    }
                }
            }
            let password = self.password_prompt(*id).and_then(|prompt| {
                if prompt.offer {
                    Some(t("Save this password for the next prompt here? Ctrl-Shift-Enter saves it; any other key dismisses"))
                } else if prompt.can_fill() {
                    Some(t("A saved password matches this prompt. Ctrl-Shift-Enter types it"))
                } else {
                    None
                }
            });
            self.draw_popup_hint(g, *rect, Layer::Password(*id), password);
            let broadcast_hint = self.broadcast_hint(*id).then(|| {
                if self.broadcast == Some(crate::app::Broadcast::AllTabs) { t("Typing goes to every tab. Click here to stop.") } else { t("Typing goes to every pane of this tab. Click here to stop.") }
            });
            self.draw_popup_hint(g, *rect, Layer::Broadcast(*id), broadcast_hint);
            let copy_hint = self.copy_mode.filter(|mode| mode.pane == *id && self.search.is_none()).map(|_| match &self.copy_search.prompt {
                Some((backwards, query)) => tf("Selection search  {direction}{query}▏", &[("direction", if *backwards { "?" } else { "/" }), ("query", query)]),
                None => t("Selection mode: arrows or h j k l move · w b e E words · % bracket · / ? search · v V Ctrl-V select · y copy · Esc exit").to_owned(),
            });
            self.draw_popup_hint(g, *rect, Layer::CopyMode(*id), copy_hint.as_deref());
            let layer = Layer::Transfer(*id);
            let transfer = self.offers.get(id);
            let from = self.layers.start(&mut g.dl, layer, self.layers.opened(layer, transfer.is_some()), POP);
            if let Some((state, typed)) = transfer {
                let running = *state == crate::app::PaneTransfer::Running && show_pane_busy;
                let frame = self.draw_offer(g, *rect, *state, typed, running);
                if running {
                    let area = Rect::new(frame.x + (12.0 * s).round(), frame.y, (16.0 * s).round(), frame.h);
                    draw_busy_spinner(&mut g.dl, &mut self.busy, area, s, theme.accent);
                }
                self.layers.pop(&mut g.dl, layer, from, frame, 0, POP);
            }
            if let Some(fraction) = self.panes.get(id).and_then(|p| p.paste_progress.front()).and_then(|progress| progress.fraction()) {
                let (frame, cancel) = crate::paste_editor::progress_rect(*rect, s);
                g.dl.round_rect(frame, theme.overlay, 4.0 * s);
                let label = Rect::new(frame.x, frame.y, (frame.w - cancel.w).max(0.0), frame.h);
                let ui = FontStyle::new(FontFamily::Ui, 12.0 * s, false);
                centered(g, label, &tf("Pasting {percent}%", &[("percent", &format!("{:.0}", fraction * 100.0))]), ui, theme.text);
                centered(g, cancel, "×", ui, theme.text);
                g.dl.rect(Rect::new(frame.x, frame.bottom() - 3.0 * s, frame.w * fraction, 3.0 * s), theme.accent);
            }
            let flash = self.bell_alpha(*id, now);
            if flash > 0.0 {
                self.motion = true;
                g.dl.rect(*rect, theme.foreground.alpha((44.0 * flash).round() as u8));
            }
            self.draw_pane_header(g, *id, *rect, focus == Some(*id), show_pane_busy, now);
            let layer = Layer::SshAuth(*id);
            let panel = self.ssh_auth.get(id);
            let host_key = self.ssh_host_keys.get(id);
            let from = self.layers.start(&mut g.dl, layer, host_key.map(|panel| panel.opened_at).or(panel.map(|panel| panel.opened_at)), POP);
            if let Some(host_key) = host_key {
                let pane = self.pane_terminal_rect(*id, *rect);
                let frame = self.draw_ssh_host_key(g, pane, host_key, focus == Some(*id));
                self.layers.pop(&mut g.dl, layer, from, frame, 1, POP);
            } else if let Some(panel) = panel {
                let pane = self.pane_terminal_rect(*id, *rect);
                let geo = panel.geometry(pane, s);
                let phase = (panel.pending && show_pane_busy && geo.entries.first().is_some_and(|(_, row)| row.w >= 24.0 * s))
                    .then(|| self.busy.phase());
                let frame = self.draw_ssh_auth(g, pane, panel, geo, focus == Some(*id), phase);
                self.layers.pop(&mut g.dl, layer, from, frame, 1, POP);
            }
            if visual != *rect {
                g.dl.confine(pane_from, visual);
            }
        }
        self.finish_cursor_frame(previous_blink, now);
        for index in 0..self.layout.headers.len() {
            let id = self.layout.headers[index];
            self.draw_stack_header(g, id, self.pane_motion.pane(id, now));
        }
        for sp in &self.layout.splitters {
            g.dl.rect(self.pane_motion.splitter(&sp.path, now), theme.divider);
        }
        self.draw_pane_rearrangement(g, now);
        self.draw_drop_hint(g);
        self.draw_ssh_status_tip(g, content, now);
        let mut controls = std::mem::take(&mut self.control_motion);
        let mut control_frame = controls.begin(now, self.animations());
        let sidebar_above_settings = sidebar.is_none() && self.settings.as_ref().is_some_and(|page| {
            page.editor.is_none() && page.group_editor.is_none() && page.scheme_editor.is_none() && page.vault_dialog.is_none()
        });
        if !sidebar_above_settings {
            self.draw_sliding_sidebar(g, sidebar_width, now, &mut control_frame);
        }
        if self.vault_prompt.as_ref().is_some_and(|dialog| dialog.kind == crate::vault_settings::DialogKind::Startup) {
            g.dl.rect(content, theme.surface);
            self.draw_window_vault(g, content);
            self.motion |= self.layers.finish() | self.busy.finish() | control_frame.finish();
            self.control_motion = controls;
            g.dl.full_damage = true;
            self.mark_drawn(now);
            return;
        }
        if self.tabs.is_empty() {
            self.draw_start_page(g);
        }
        let content_layers = g.dl.instances.len();
        self.draw_sliding_search(g, now);
        self.draw_search_fault(g);
        self.draw_settings(g, now, &mut control_frame);
        if sidebar_above_settings {
            self.draw_sliding_sidebar(g, sidebar_width, now, &mut control_frame);
        }
        self.motion |= control_frame.finish();
        self.control_motion = controls;

        self.draw_sliding_files(g, now);
        self.draw_global_transfers(g, content);
        g.dl.confine(content_layers, content);
        self.draw_workspace_panel(g);
        self.draw_snippets(g);
        let overlays = g.dl.instances.len();
        self.draw_quick_selection(g);
        self.draw_chord_hint(g, now);
        self.draw_overlay(g, now);
        let layer = Layer::ForwardForm;
        let form = self.ssh_forward_form.as_ref();
        let from = self.layers.start(&mut g.dl, layer, self.layers.opened(layer, form.is_some()), POP);
        if let Some(form) = form {
            let frame = self.draw_ssh_forward_form(g, content, form);
            self.layers.pop(&mut g.dl, layer, from, frame, 1, POP);
        }
        self.draw_update_notice(g);
        g.dl.confine(overlays, content);
        self.draw_pane_overview(g, m);
        let dialogs = g.dl.instances.len();
        self.draw_paste(g, m);
        self.draw_paste_editor(g);
        self.draw_close(g);
        self.draw_tab_toast(g, now);
        if let Some((rect, button)) = self.undo_toast_rect(now) {
            let scale = self.ui();
            let hover = button.contains(self.mouse.0, self.mouse.1);
            let font = FontStyle::new(FontFamily::Ui, (13.0 * scale).round(), false);
            g.dl.shadow(rect, self.theme.shadow, 8.0 * scale, 10.0 * scale);
            g.dl.round_rect(rect, self.theme.overlay, 8.0 * scale);
            g.dl.outline(rect, self.theme.overlay_border, 8.0 * scale, scale.max(1.0));
            centered(g, Rect::new(rect.x, rect.y, button.x - rect.x, rect.h), t("Closed"), font, self.theme.text);
            let fill = if hover && self.undo_pressed { self.theme.accent.alpha(0x66) } else if hover { self.theme.accent.alpha(0x38) } else { self.theme.button_hover };
            g.dl.round_rect(button, fill, 5.0 * scale);
            if self.undo_pressed || hover && self.focused {
                g.dl.outline(button.inset(-2.0 * scale, -2.0 * scale), self.theme.accent, 7.0 * scale, scale.max(1.0));
            }
            centered(g, button, t("Undo"), FontStyle::new(FontFamily::Ui, (13.0 * scale).round(), true), self.theme.accent);
        }
        self.draw_workspace_offer(g, now);
        self.draw_crash_notice(g);
        self.draw_window_vault(g, content);
        g.dl.confine(dialogs, content);
        self.draw_menu(g, now);
        self.draw_mru(g);
        g.dl.instances.append(&mut self.tab_strip.floating);
        self.motion |= self.layers.finish() | self.busy.finish();
        self.mark_drawn(now);
    }

    fn draw_start_page<B: TextBackend>(&self, g: &mut Gfx<B>) {
        use crate::keymap::{format_binding, Action};
        use crate::start::Entry;

        let page = self.start_page();
        let s = self.ui();
        let ui = FontStyle::new(FontFamily::Ui, (14.0 * s).round(), false);
        let small = FontStyle::new(FontFamily::Ui, (11.5 * s).round(), false);
        let first = page.row(0);
        let last = page.row(page.entries.len() - 1);
        let panel = Rect::new(first.x, first.y, first.w, last.bottom() - first.y).inset(-5.0 * s, -5.0 * s);
        g.dl.set_clip(Some(self.chrome.content));
        g.dl.round_rect(panel, self.theme.surface, 8.0 * s);
        g.dl.outline(panel, self.theme.overlay_border, 8.0 * s, s.max(1.0));
        for (i, entry) in page.entries.iter().enumerate() {
            let row = page.row(i);
            g.dl.set_clip(Some(row));
            if i == page.selected {
                g.dl.round_rect(row, self.theme.accent.alpha(0x38), 5.0 * s);
            } else if row.contains(self.layer_mouse(Owner::Base).0, self.layer_mouse(Owner::Base).1) && self.overlay.is_none() {
                g.dl.round_rect(row, self.theme.button_hover, 5.0 * s);
            }
            let side = (22.0 * s).round();
            let mark = Rect::new(row.x + 10.0 * s, row.y + ((row.h - side) / 2.0).round(), side, side);
            let (label, action, symbol) = match entry {
                Entry::NewTab => (t("New tab"), Action::NewTab, "+"),
                Entry::AllProfiles => (t("All profiles…"), Action::ProfileSelector, "…"),
                Entry::Settings => (t("Settings"), Action::Settings, "\u{2699}"),
                Entry::Recent(n) => {
                    let p = &self.profiles[*n];
                    let (badge, tint) = self.profile_badge(*n);
                    g.dl.round_rect(mark, Color::rgb(tint), 5.0 * s);
                    let px = if badge.chars().count() > 2 { 8.5 } else { 10.0 };
                    centered(g, mark, &badge, FontStyle::new(FontFamily::Ui, (px * s).round(), true), Color::rgb(0xFFFFFF));
                    (p.name.as_str(), Action::Tab(i as u8), "")
                }
            };
            if !symbol.is_empty() {
                centered(g, mark, symbol, ui, self.theme.text_dim);
            }
            let x = mark.right() + 10.0 * s;
            let mut right = row.right() - 10.0 * s;
            if let Some(hint) = self.keymap.bindings_of(&action).next().map(format_binding) {
                let w = g.measure(&hint, small);
                if right - x - w >= 90.0 * s {
                    let y = baseline(g, row, small);
                    g.text(right - w, y, &hint, small, self.theme.text_dim, w + 1.0);
                    right -= w + 10.0 * s;
                }
            }
            let y = baseline(g, row, ui);
            g.text(x, y, label, ui, self.theme.text, (right - x).max(0.0));
        }
        g.dl.set_clip(None);
    }

    fn draw_pane_overview<B: TextBackend>(&mut self, g: &mut Gfx<B>, m: Metrics) {
        let Some(selected) = self.overview else { return };
        let cards = self.overview_cards().1;
        if cards.is_empty() { self.overview = None; return; }
        let selected = if cards.iter().any(|c| c.pane == selected) { selected } else { cards[0].pane };
        self.overview = Some(selected);
        let theme = self.theme;
        let s = self.ui();
        let ui = FontStyle::new(FontFamily::Ui, 12.0 * s, false);
        g.dl.rect(Rect::new(0.0, 0.0, self.size.0, self.size.1), theme.chrome);
        self.frame_cells.overview_remaining = 32;
        for card in cards {
            let frame = card.rect;
            let inner = frame.inset(4.0 * s, 4.0 * s);
            let label_h = (24.0 * s).min(inner.h * 0.4);
            let area = Rect::new(inner.x, inner.y, inner.w, inner.h - label_h);
            g.dl.round_rect(frame, theme.surface, 5.0 * s);
            if let Some(pane) = self.panes.get(&card.pane) {
                let size = pane.terminal.lock().size();
                let rect = Rect::new(0.0, 0.0, 1000.0, 1000.0);
                let grid = pane_inner_with(self.pane_terminal_rect(card.pane, rect), s, &self.config.terminal);
                let source = Rect::new(0.0, 0.0, m.w * size.cols as f32 + rect.w - grid.w, m.h * size.rows as f32 + rect.h - grid.h);
                let scale = crate::overview::preview_scale(area, source);
                let origin = crate::overview::preview_origin(area, grid, scale);
                let from = g.dl.instances.len();
                g.dl.rect(source, theme.background);
                self.draw_pane(g, card.pane, (source, source), false, (m, 0.0, 0.0), (1.0, false));
                g.dl.fit_preview(from, origin, scale, area);
            }
            let label = Rect::new(inner.x, area.bottom(), inner.w, label_h);
            centered(g, label, &card.title, ui, theme.text);
            g.dl.outline(frame, if card.pane == selected { theme.accent } else { theme.overlay_border }, 5.0 * s, s.max(1.0));
        }
    }

    fn draw_stack_header<B: TextBackend>(&self, g: &mut Gfx<B>, id: PaneId, area: Rect) {
        let Some(p) = self.panes.get(&id) else { return };
        let s = self.ui();
        let theme = self.theme;
        let ui = FontStyle::new(FontFamily::Ui, 12.0 * s, false);
        g.dl.set_clip(Some(area));
        g.dl.rect(area, if area.contains(self.layer_mouse(Owner::Base).0, self.layer_mouse(Owner::Base).1) { theme.button_hover } else { theme.surface });
        let x = stack_title_start(g, area, &p.profile, s);
        let y = baseline(g, area, ui);
        g.text(x, y, p.name.as_ref().or(p.title.as_ref()).unwrap_or(&p.profile.name), ui, theme.text, (area.right() - x - 5.0 * s).max(0.0));
        g.dl.rect(Rect::new(area.x, area.bottom() - s, area.w, s), theme.divider);
        g.dl.set_clip(None);
    }

    fn draw_pane_rearrangement<B: TextBackend>(&mut self, g: &mut Gfx<B>, now: Instant) {
        let s = self.ui();
        let theme = self.theme;
        let line = (1.0 * s).round().max(1.0);
        let rearranging = self.rearranging();
        let drop = self.pane_drag_hover().map(|(rect, zone)| (rect, zone, true))
            .or_else(|| self.tab_drag_hover().map(|(rect, zone)| (rect, zone, false)));
        let animate = self.animations();
        let (labels_alpha, drop_alpha, moving) = self.rearrange_motion.settle(rearranging, drop.map(|(rect, _, _)| rect), animate, now);
        self.motion |= moving;
        if let Some(state) = self.rearrange.as_ref().filter(|_| rearranging && labels_alpha > 0.0) {
            let from = g.dl.instances.len();
            let count = self.layout.panes.len();
            let ui = FontStyle::new(FontFamily::Ui, (13.0 * s).round(), true);
            for (i, (pane, rect)) in self.layout.panes.iter().enumerate() {
                let rect = self.pane_terminal_rect(*pane, *rect);
                let label = crate::rearrange::pane_label(i, count);
                let w = (g.measure(&label, ui) + 16.0 * s).round();
                let badge = Rect::new(rect.x + 10.0 * s, rect.y + 10.0 * s, w, (24.0 * s).round());
                let selected = state.first == Some(*pane);
                g.dl.set_clip(Some(rect));
                g.dl.round_rect(badge, if selected { theme.accent } else { theme.overlay }, (5.0 * s).round());
                g.dl.outline(badge, theme.accent, (5.0 * s).round(), line);
                centered(g, badge, &label, ui, if selected { theme.on_accent } else { theme.text });
            }
            g.dl.set_clip(None);
            if labels_alpha < 1.0 {
                g.dl.fade(from, labels_alpha);
            }
        }
        if let Some((rect, active, center_swap)) = drop.filter(|_| drop_alpha > 0.0) {
            let from = g.dl.instances.len();
            self.draw_drop_zones(g, rect, active, center_swap);
            if drop_alpha < 1.0 {
                g.dl.fade(from, drop_alpha);
            }
        }
    }

    fn draw_drop_zones<B: TextBackend>(&self, g: &mut Gfx<B>, rect: Rect, active: crate::rearrange::DropZone, center_swap: bool) {
        use crate::panes::Side;
        use crate::rearrange::DropZone;
        let s = self.ui();
        let theme = self.theme;
        let line = (1.0 * s).round().max(1.0);
        let ui = FontStyle::new(FontFamily::Ui, (18.0 * s).round(), false);
        g.dl.set_clip(Some(rect));
        for (zone, area) in crate::rearrange::drop_zones(rect) {
            let r = area.inset(line, line);
            let chosen = zone == active;
            g.dl.round_rect(r, if chosen { theme.accent.alpha(0x78) } else { theme.overlay.alpha(0xC8) }, (4.0 * s).round());
            g.dl.outline(r, if chosen { theme.accent } else { theme.overlay_border }, (4.0 * s).round(), line);
            let ink = if chosen { Color::rgb(0xFFFFFF) } else { theme.text_dim };
            if r.w < 18.0 * s || r.h < 18.0 * s {
                continue;
            }
            let angle = match zone {
                DropZone::Side(Side::Left) => 180.0,
                DropZone::Side(Side::Right) => 0.0,
                DropZone::Side(Side::Top) => 270.0,
                DropZone::Side(Side::Bottom) => 90.0,
                DropZone::Center => {
                    centered(g, r, if center_swap { "↔" } else { "+" }, ui, ink);
                    continue;
                }
            };
            g.dl.chevron((r.x + r.w / 2.0, r.y + r.h / 2.0), 12.0 * s, angle, 1.5 * s, ink);
        }
        g.dl.set_clip(None);
    }

    fn prepare_pane(&mut self, id: PaneId, size: Size, m: Metrics) {
        let entire = pane_inner_with(self.chrome.content,self.ui(),&self.config.terminal);
        let mapped = self.mux_resize(id,Size::new((entire.w/m.w) as usize,(entire.h/m.h) as usize));
        let Some(pane) = self.panes.get_mut(&id) else { return };
        if !pane.prepare_folder(&self.home) { return; }
        if let Some(mut launch) = pane.pending.take_if(|launch| !launch.waiting_for_serial()) {
            launch.cols = size.cols as u16;
            launch.rows = size.rows as u16;
            {
                let mut t = pane.terminal.lock();
                t.resize(size);
                t.set_cell_pixels(m.w as u16, m.h as u16);
            }
            if pane.host_id.is_none() {
                pane.restore_history();
            }
            pane.size = size;
            pane.ssh_connecting = launch.ssh.is_some();
            if pane.ssh_connecting {
                self.ssh_status.entry(id).or_default().connecting(false);
            }
            pane.retry_launch = Some(Box::new(launch.clone()));
            self.effects.push(Effect::Spawn { pane: id, launch, terminal: pane.terminal.clone(), reconnecting: false });
            self.effects.append(&mut pane.queued_inputs);
            if !pane.queued.is_empty() {
                self.effects.push(Effect::Write { pane: id, origin: Some(id), bytes: std::mem::take(&mut pane.queued) });
            }
        } else if !pane.fixed_grid && pane.size != size {
            let live = !mapped && pane.exited.is_none() && pane.pending.is_none() && !pane.profile.viewer;
            {
                let mut t = pane.terminal.lock();
                let anchor = self.copy_mode.filter(|mode| mode.pane == id).map(|mode| mode.before_resize(&mut t));
                if live { t.resize_session(size); } else { t.resize(size); }
                if let Some(anchor) = anchor { self.copy_mode = Some(anchor.after_resize(&mut t)); }
                t.set_cell_pixels(m.w as u16, m.h as u16);
            }
            pane.size = size;
            if live {
                self.effects.push(Effect::Resize { pane: id, cols: size.cols as u16, rows: size.rows as u16 });
            }
        }
    }

    fn prepare_background_tabs(&mut self, m: Metrics) {
        let content = self.chrome.content;
        let s = self.ui();
        let gap = (1.0 * s).round().max(1.0);
        if self.background_launches.is_empty() { return; }
        let mut ready = std::mem::take(&mut self.background_launches);
        ready.retain(|&id| {
            let Some(pending) = self.panes.get(&id).and_then(|p| p.pending.as_ref()) else { return false };
            if pending.waiting_for_serial() || self.panes[&id].folder.inherited.as_ref().is_some_and(|r| !r.ready()) {
                self.background_launches.push(id);
                return false;
            }
            true
        });
        if ready.is_empty() { return; }
        let mut pending: std::collections::HashMap<_, _> = ready.iter().map(|&id| (id, None)).collect();
        let mut remaining = pending.len();
        for tab in self.all_tabs() {
            if !tab.root.any_pane(|id| pending.contains_key(&id)) { continue; }
            #[cfg(test)]
            BACKGROUND_LAYOUTS.set(BACKGROUND_LAYOUTS.get() + 1);
            for (id, rect) in tab.root.layout_scaled(content, gap, s).panes {
                if let Some(slot) = pending.get_mut(&id) {
                    *slot = Some(rect);
                    remaining -= 1;
                }
            }
            if remaining == 0 { break; }
        }
        for id in ready {
            if let Some(Some(rect)) = pending.remove(&id) {
                let inner = pane_inner_with(self.pane_terminal_rect(id, rect), s, &self.config.terminal);
                let size = Size::new((inner.w / m.w).floor().max(2.0) as usize, (inner.h / m.h).floor().max(1.0) as usize);
                self.prepare_pane(id, size, m);
            }
        }
    }

    fn draw_terminal_background<B: TextBackend>(&self, g: &mut Gfx<B>, rect: Rect) -> bool {
        let Some(bitmap) = &self.background.bitmap else { return false };
        let appearance = &self.config.appearance;
        let alpha = (appearance.background_image_opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
        if alpha > 0 {
            if let Some(placement) = crate::background::placement(rect, bitmap.source_size, appearance.background_image_fit) {
                g.draw_background_image(placement.rect, placement.tile, alpha);
                return true;
            }
        }
        false
    }

    fn draw_git_view<B: TextBackend>(&self, g: &mut Gfx<B>, id: PaneId, rect: Rect, m: Metrics) {
        let v = &self.git_views[&id];
        let (list, patch) = crate::git_diff::columns(rect);
        let theme = self.theme;
        let s = self.ui();
        let mono = FontStyle::new(FontFamily::Mono, m.px, false);
        let ui = FontStyle::new(FontFamily::Ui, 12.0 * s, false);
        let page = (rect.h / m.h).ceil().max(1.0) as usize;
        g.dl.set_clip(Some(list));
        g.dl.rect(list, theme.surface);
        for (i, entry) in v.files.iter().enumerate().skip(v.list_top).take(page) {
            let row = Rect::new(list.x, list.y + (i - v.list_top) as f32 * m.h, list.w, m.h);
            if i == v.selected { g.dl.rect(row, theme.tab_active); }
            let y = baseline(g, row, ui);
            let name = entry.path.to_string_lossy();
            let letters = String::from_utf8_lossy(&entry.status);
            g.text(row.x + 5.0 * s, y, &letters, mono, theme.accent, 2.0 * m.w);
            let x = row.x + 2.0 * m.w + 10.0 * s;
            g.text(x, y, &name, ui, theme.text, (row.right() - x).max(0.0));
        }
        g.dl.rect(Rect::new(list.right() - s, list.y, s, list.h), theme.divider);
        g.dl.set_clip(Some(patch));
        g.dl.rect(patch, theme.background);
        let palette = self.pane_palette(id);
        if !v.notice.is_empty() { centered(g, patch, &v.notice, ui, theme.text_dim); }
        for (i, line) in v.lines.iter().skip(v.top).take(page).enumerate() {
            let ink = match line.as_bytes().first() { Some(b'+') => color(palette.ansi[2]), Some(b'-') => color(palette.ansi[1]),
                Some(b'@') => theme.accent, _ => theme.text };
            let shown: String = line.chars().skip(v.left).take((patch.w / m.w).ceil().max(0.0) as usize + 1).collect();
            g.text(patch.x + 6.0 * s, patch.y + i as f32 * m.h + m.baseline, &shown, mono, ink, (patch.w - 8.0 * s).max(0.0));
        }
        g.dl.set_clip(None);
    }

    fn draw_file_view<B: TextBackend>(&mut self, g: &mut Gfx<B>, id: PaneId, rect: Rect, inner: Rect, m: Metrics) {
        use crate::file_viewer::{Document, Style, Viewer};
        let theme = self.theme;
        let s = self.ui();
        let Some(view) = self.file_viewers.get_mut(&id) else { return };
        view.links.clear();
        view.buttons.clear();
        g.dl.set_clip(Some(rect));
        g.dl.rect(rect, theme.background);
        match &*view.document {
            Document::Image(bitmap) => {
                let key = Viewer::image_key(id);
                if let Some(place) = crate::background::placement(inner, bitmap.source_size, crate::background::Fit::Contain) {
                    let r = place.rect;
                    let (w, h) = (r.w * view.zoom, r.h * view.zoom);
                    let drawn = g.streamed_full_image(key, bitmap.size, &bitmap.rgba, Rect::new(r.x + (r.w - w) * 0.5, r.y + (r.h - h) * 0.5, w, h));
                    let retry = !drawn && !view.image_failed;
                    view.image_failed = !drawn;
                    if !drawn {
                        let ui = FontStyle::new(FontFamily::Ui, 13.0 * s, false);
                        g.dl.outline(inner, theme.overlay_border, 0.0, s);
                        centered(g, inner, t("Not enough space to display the image"), ui, theme.text_dim);
                        if retry { self.image_deadline = Some(self.clock()); }
                    }
                }
            }
            Document::Text(text) => {
                let height = (m.h * 1.28).ceil().max(1.0);
                view.page = (inner.h / height).floor().max(1.0) as usize;
                view.top = view.top.min(text.len().saturating_sub(view.page));
                let mono = FontStyle::new(FontFamily::Mono, m.px, false);
                let digits = text.len().max(1).ilog10() + 1;
                let gutter = (digits + 2) as f32 * m.w;
                let cols = (inner.w / m.w.max(1.0)).ceil() as usize + 8;
                for i in view.top..(view.top + view.page + 1).min(text.len()) {
                    let (style, source) = text.line(i).unwrap();
                    let row = Rect::new(inner.x, inner.y + (i - view.top) as f32 * height, inner.w, height);
                    let mut x = row.x + 5.0 * s;
                    let font = match style {
                        Style::Heading(n) => FontStyle::new(FontFamily::Ui, m.px * (1.38 - 0.05 * f32::from(n)), true),
                        Style::Body | Style::Bullet => FontStyle::new(FontFamily::Ui, m.px, false),
                        _ => mono,
                    };
                    let y = baseline(g, row, font);
                    match style {
                        Style::Plain => { g.text(x, y, &(i + 1).to_string(), mono, theme.text_dim, gutter); x += gutter; }
                        Style::Fence(block) => {
                            use crate::file_viewer::BlockAction;
                            g.dl.rect(row, theme.surface);
                            let style = FontStyle::new(FontFamily::Ui, 12.0*s, false);
                            let mut right = row.right() - 3.0*s;
                            for (action, label) in [(BlockAction::Run, crate::i18n::t("Run")), (BlockAction::Insert, crate::i18n::t("Insert")), (BlockAction::Copy, crate::i18n::t("Copy"))] {
                                if action == BlockAction::Run && !crate::file_viewer::shell_block(source) { continue; }
                                let width = g.measure(label, style) + 14.0*s;
                                let button = Rect::new(right-width, row.y+s, width, row.h-2.0*s);
                                if button.x < row.x { break; }
                                g.dl.round_rect(button, theme.overlay, 3.0*s);
                                centered(g, button, label, style, theme.text);
                                view.buttons.push((button, block, action));
                                right = button.x - 4.0*s;
                            }
                            g.text(x+3.0*s, y, &display_prefix(source, cols), mono, theme.text_dim, (right-x-5.0*s).max(0.0));
                            continue;
                        }
                        Style::Code => { g.dl.rect(row, theme.surface); x += 8.0 * s; }
                        Style::Bullet => { g.text(x, y, "•", font, theme.text_dim, m.w * 2.0); x += m.w * 2.0; }
                        _ => {}
                    }
                    if matches!(style, Style::Plain | Style::Code) {
                        let visible = source.chars().skip(view.left).take(cols * 2).collect::<String>().replace('\t', "    ");
                        g.text(x, y, &visible, font, theme.text, (row.right() - x).max(0.0));
                        continue;
                    }
                    let mut rest = source;
                    while x < row.right() {
                        let (prefix, link) = match crate::file_viewer::next_link(rest) {
                            Some((prefix, label, address, tail)) => (prefix, Some((label, address, tail))),
                            None => (rest, None),
                        };
                        let prefix: String = prefix.chars().take(cols * 3).collect();
                        x += g.text(x, y, &prefix, font, theme.text, (row.right() - x).max(0.0));
                        let Some((label, address, tail)) = link else { break };
                        if x >= row.right() { break; }
                        let label: String = label.chars().take(cols * 3).collect();
                        let w = g.text(x, y, &label, font, theme.accent, row.right() - x);
                        let end = source.len() - tail.len() - 1;
                        view.links.push((Rect::new(x, row.y, w, row.h), i, end - address.len()..end));
                        g.dl.rect(Rect::new(x, (y + s).round(), w, s.max(1.0)), theme.accent);
                        x += w;
                        rest = tail;
                    }
                }
            }
        }
        g.dl.set_clip(None);
    }

    pub(crate) fn release_hidden_caches(&mut self, now: std::time::Instant) {
        let previous = self.frame_stamp.0;
        self.frame_stamp = (previous + 1, Some(now));
        let panes = &self.panes;
        self.drawn_panes.retain(|id, _| panes.contains_key(id));
        for (id, pane) in &mut self.panes {
            let fresh = self.drawn_panes.get(id).is_some_and(|(frame, at)| *frame == previous || now.saturating_duration_since(*at) < HIDDEN_CACHE_LIFETIME);
            if !fresh && (!pane.row_cache.rows.is_empty() || pane.screen_mask.has_cache()) {
                pane.screen_mask = Default::default();
                pane.row_cache = Default::default();
                pane.highlight_cache = Default::default();
            }
        }
    }

    fn draw_pane<B: TextBackend>(&mut self, g: &mut Gfx<B>, id: PaneId, (pane_rect, visual): (Rect, Rect), focused: bool, (m, sidebar_gap, show_from): (Metrics, f32, f32), (blink_alpha, blinking): (f32, bool)) {
        if let (frame, Some(at)) = self.frame_stamp { self.drawn_panes.insert(id, (frame, at)); }
        let s = self.ui();
        let rect = self.pane_terminal_rect(id, pane_rect);
        let inner = pane_inner_with(rect, s, &self.config.terminal);
        let size = Size::new((inner.w / m.w).floor().max(2.0) as usize, (inner.h / m.h).floor().max(1.0) as usize);
        if self.git_views.contains_key(&id) {
            let from = g.dl.instances.len();
            self.draw_git_view(g, id, rect, m);
            if visual != pane_rect { g.dl.confine(from, visual); }
            return;
        }
        if self.file_viewers.contains_key(&id) {
            let start = g.dl.instances.len();
            self.draw_file_view(g, id, rect, inner, m);
            if visual != pane_rect { g.dl.refit(start, pane_rect, visual); }
            return;
        }
        if self.overview.is_none() { self.prepare_pane(id, size, m); }
        let window_focused = self.terminal_has_focus();
        let typing = focused && self.pane_has_keys() && self.search.is_none() && !self.ssh_auth_active();
        let palette = self.pane_palette(id);
        let now = self.clock();
        let Some(pane) = self.panes.get_mut(&id) else { return };
        let theme = self.theme;
        let frozen = self.rewind.as_ref().filter(|v| v.pane == id);
        let stamp = frozen.map(|v| v.stamp);
        let terminal = frozen.map_or_else(|| pane.terminal.clone(), |v| v.screen.clone());
        let screen_mask = self.config.privacy.mask_secrets == crate::config::MaskSecrets::ScreenAndCopies;
        if self.config.privacy.mask_secrets != crate::config::MaskSecrets::Off {
            pane.screen_mask.frame(&terminal, self.secret_patterns.as_deref().filter(|_| screen_mask));
            self.mask_pending |= pane.screen_mask.pending;
        }
        let mut t = terminal.lock();
        if let Some(due) = stamp.is_none().then(|| t.animate_images(now)).flatten() {
            self.image_deadline = Some(self.image_deadline.map_or(due, |prior| prior.min(due)));
        }
        let searching = stamp.is_none() && self.search.as_ref().is_some_and(|s| s.pane == id);
        if searching && self.pane_search.stale(&mut t) {
            drop(t);
            self.rerun_search();
            t = terminal.lock();
        }
        let mut has_matches = false;
        let matches = if searching {
            let status = t.search_status().unwrap_or_default();
            has_matches = status.count != 0;
            if let Some(bar) = &mut self.search {
                bar.current = self.pane_search.current(status.current);
                bar.count = status.count + self.pane_search.archived;
                bar.missing = !bar.pending && !bar.error && !bar.query.is_empty() && bar.count == 0;
            }
            let mut matches = std::mem::take(&mut self.pane_search.matches);
            t.visible_matches_into(&mut matches);
            self.pane_search.ruler = t.search_ruler();
            crate::search::compact_matches(&mut matches);
            matches
        } else {
            Vec::new()
        };
        let overrides = *t.colors();
        let default_bg = palette.background(&overrides);
        if default_bg != self.palette.background {
            let from = g.dl.instances.len();
            g.dl.rect(Rect::new(pane_rect.x - sidebar_gap, pane_rect.y, pane_rect.w + sidebar_gap, pane_rect.h), rgb(default_bg));
            if visual != pane_rect {
                g.dl.refit(from, pane_rect, visual);
            }
        }
        let left = rect.x.max(show_from);
        g.dl.set_clip(Some(Rect::new(left, rect.y, (rect.right() - left).max(0.0), rect.h)));
        let image = self.draw_terminal_background(g, rect);
        let (ox, oy) = (inner.x, inner.y);
        let cell_rect = |line: usize, col: usize, cols: usize| Rect::new(ox + col as f32 * m.w, oy + line as f32 * m.h, m.w * cols as f32, m.h);
        let selection_bg = palette.selection;
        let mut cache = std::mem::take(&mut self.panes.get_mut(&id).unwrap().row_cache);
        let cache_enabled = !crate::row_cache::full_redraw() && stamp.is_none() && (self.overview.is_none() || self.frame_cells.overview_remaining > 0);
        if self.overview.is_some() { self.frame_cells.overview_remaining = self.frame_cells.overview_remaining.saturating_sub(1); }
        let mut blend = self.config.font.text_blend();
        if image || self.theme.background.0 >> 24 < 255 { blend.mode = aster_gfx::text_blend::Blending::Linear; }
        let style = crate::row_cache::Style {
            blend,
            fit_icons: self.config.font.fit_icons,
            metrics: m, inner, clip: Rect::new(left,rect.y,(rect.right()-left).max(0.0),rect.h), palette,
            overrides: std::array::from_fn(|i| overrides[i]), size: t.size(), offset: t.display_offset(),
            ligatures: self.config.terminal.ligatures, contrast: self.config.terminal.minimum_contrast_ratio, atlas: g.atlas_generation(), search_colors: [theme.search_match,theme.search_current],
        };
        let scrolled = !screen_mask && cache.scroll_to(style.offset);
        let reset_rows = cache.prepare(style, cache_enabled);
        g.dl.full_damage |= reset_rows || scrolled || visual != pane_rect;
        let terminal_from = g.dl.instances.len();
        let (cursor, frame_selection) = t.frame_cursor_selection();
        let show_cursor = cursor.shape != CursorShape::Hidden;
        let cursor_color = overrides[aster_vt::NamedColor::Cursor].unwrap_or(palette.cursor);
        let cur_cols = if cursor.wide { 2 } else { 1 };
        let cr = cell_rect(cursor.line, cursor.col, cur_cols);
        let active_cursor = focused && window_focused;
        let cursor_alpha = if active_cursor { blink_alpha } else { 1.0 };
        let cursor_visible = show_cursor && (!active_cursor || !typing || self.preedit.is_empty());
        if active_cursor && cursor_visible { self.blink_pane = Some(id); }
        self.motion |= active_cursor && cursor_visible && blinking;
        let draw_cursor = cursor_visible && cursor_alpha > 0.0;
        let block = draw_cursor && active_cursor && matches!(cursor.shape, CursorShape::Block);
        for (line,row) in cache.rows.iter_mut().enumerate() {
            let selection = frame_selection.columns(line);
            let start = matches.partition_point(|m| m.line < line);
            let end = start + matches[start..].partition_point(|m| m.line == line);
            let changed = row.selection != selection || row.matches != matches[start..end];
            if changed { row.selection = selection; row.matches.clear(); row.matches.extend_from_slice(&matches[start..end]); }
            let current = (block && cursor.line == line).then_some((cursor.col, cursor_alpha.to_bits()));
            row.dirty = reset_rows || row.retry || changed || row.block != current;
            row.block = current;
        }
        let sequence = (self.panes[&id].generation, t.seq());
        let generations = if screen_mask {
            let screen = &mut self.panes.get_mut(&id).unwrap().screen_mask;
            screen.validate(&mut t);
            self.mask_pending |= screen.pending;
            for (index, row) in cache.rows.iter_mut().enumerate() {
                let hits = screen.row(index);
                if row.secrets.iter().ne(hits.iter().map(|h| &h.columns)) {
                    row.dirty = true;
                    row.secrets.clear();
                    row.secrets.extend(hits.iter().map(|h| h.columns.clone()));
                }
            }
            screen.generations.as_slice()
        } else if !reset_rows && !scrolled && cache.sequence == Some(sequence) {
            &[]
        } else { t.row_generations() };
        cache.sequence = (!screen_mask).then_some(sequence);
        let compare = !reset_rows && !screen_mask && (scrolled || !generations.is_empty()
            && cache.rows.iter().zip(generations).all(|(row, generation)| row.generation != *generation));
        for (row,generation) in cache.rows.iter_mut().zip(generations) {
            if !screen_mask && !row.secrets.is_empty() { row.dirty = true; row.secrets.clear(); }
            row.dirty |= !compare && row.generation != *generation;
            row.generation = *generation;
        }
        self.frame_cells.clear();
        let mut previous = 0;
        for (line,row) in cache.rows.iter_mut().enumerate() {
            if !compare && !row.dirty {
                g.retain_instances(row.retained_text());
                g.dl.instances.extend_from_slice(&row.background);
                continue;
            }
            let start = g.dl.instances.len();
            let ink = self.frame_cells.ink.len();
            self.frame_cells.capture(&t, line, row.selection, &palette, !row.secrets.is_empty(), |col, width, color| {
                g.dl.rect(cell_rect(line, col, width), rgb(color));
            });
            if compare && !row.dirty {
                row.dirty = !self.frame_cells.same_row(id, previous..row.ink_end, ink);
                if !row.dirty { g.retain_instances(row.retained_text()); }
            }
            previous = row.ink_end;
            row.ink_end = self.frame_cells.ink.len();
            row.background.clear();
            if cache_enabled { row.background.extend_from_slice(&g.dl.instances[start..]); }
        }
        let mut above = false;
        let mut layer = |g: &mut Gfx<B>, cells: &mut crate::pane_frame::Cells, z: i32, column: usize, row: i32, offset: [u32; 2], pixels: [u32; 2]| {
            if !above && z >= 0 {
                std::mem::swap(&mut g.dl.instances, &mut cells.foreground);
                above = true;
            }
            let x = ox + column as f32 * m.w + offset[0] as f32;
            let y = oy + row as f32 * m.h + offset[1] as f32;
            Rect::new(x, y, pixels[0] as f32, pixels[1] as f32)
        };
        let mut deferred = None;
        for (index, image) in t.visible_images().enumerate() {
            if g.resident_slot(image.key).is_none() {
                deferred = Some((index, t.visible_image_snapshot()));
                break;
            }
            let target = layer(g, &mut self.frame_cells, image.z, image.column, image.row, image.offset, image.pixels);
            g.streamed_image(image.key,image.bitmap.size,&image.bitmap.rgba,target,image.uv);
        }
        let scrollbar = if has_matches { None } else { self.terminal_scrollbar(rect, &t) };
        let scroll = t.history().saturating_sub(t.display_offset()) as f32;
        if let Some(mode) = self.copy_mode.as_mut().filter(|mode| mode.pane == id) { *mode = mode.synced(&mut t); }
        let copy_cursor = self.copy_mode.filter(|mode| mode.pane == id).map(|mode| (mode.line + t.display_offset() as i32, mode.col)).filter(|(row, _)| (0..t.size().rows as i32).contains(row));
        let blocks = stamp.is_none().then(|| crate::command_blocks::Decorations::new(&mut t, &self.config.terminal, rect, inner, m.h, s, &mut self.panes.get_mut(&id).unwrap().decoration_text));
        let dpi = self.scale;
        let search_track = if searching { self.search_ruler_rect() } else { None };
        let pane = self.panes.get_mut(&id).unwrap();
        let highlight_cache = self.rewind.as_mut().filter(|v| v.pane == id).map_or(&mut pane.highlight_cache, |v| &mut v.highlights);
        let enabled = !self.highlight_rules.is_empty() || !pane.highlight_rules.is_empty();
        highlight_cache.capture(&t, self.highlight_generation, enabled, cache.rows.iter().map(|row| row.generation));
        drop(t);
        if let Some((index, images)) = deferred {
            #[cfg(test)]
            if terminal.try_lock_unfair().is_some() { self.frame_cells.unlocked_uploads += 1; }
            for image in &images[index..] {
                let target = layer(g, &mut self.frame_cells, image.z, image.column, image.row, image.offset, image.pixels);
                g.streamed_image(image.key,image.bitmap.size,&image.bitmap.rgba,target,image.uv);
            }
        }
        if above { std::mem::swap(&mut g.dl.instances, &mut self.frame_cells.foreground); }
        let highlights = highlight_cache.resolve(self.highlight_rules.iter().chain(&pane.highlight_rules));
        if let Some(overview) = self.pane_search.ruler.as_ref().filter(|_| searching) {
            if let Some(track) = search_track {
                self.pane_search.projection.update(track, &overview.index, overview.current_row, overview.total_lines);
            }
        }
        for hl in highlights {
            let r = cell_rect(hl.line, hl.start, hl.end.saturating_sub(hl.start).max(1));
            g.dl.rect(r, rgb(hl.color).alpha(0x38));
            let thick = (1.0 * dpi).round().max(1.0);
            g.dl.rect(Rect::new(r.x, r.bottom() - thick, r.w, thick), rgb(hl.color));
        }
        for mt in &matches {
            let r = cell_rect(mt.line, mt.start, mt.end.saturating_sub(mt.start).max(1));
            if mt.current {
                g.dl.rect(r, rgb(selection_bg));
                g.dl.outline(r, rgb(theme.search_current), 0.0, (1.0 * dpi).round().max(1.0));
            } else {
                g.dl.rect(r, rgb(theme.search_match).alpha(0x58));
            }
        }
        if searching { self.pane_search.matches = matches; }
        let thin = (1.0 * dpi).round().max(1.0);
        if draw_cursor {
            let ink = rgb(cursor_color).alpha((255.0 * cursor_alpha).round() as u8);
            match (active_cursor, cursor.shape) {
                (true, CursorShape::Block) => g.dl.rect(cr, ink),
                (true, CursorShape::Beam) => g.dl.rect(Rect::new(cr.x, cr.y, (2.0 * dpi).round().max(1.0), cr.h), ink),
                (true, CursorShape::Underline) => g.dl.rect(Rect::new(cr.x, cr.bottom() - (2.0 * dpi).round().max(1.0), cr.w, (2.0 * dpi).round().max(1.0)), ink),
                _ => g.dl.outline(cr, ink, 0.0, thin),
            }
        }
        let px = m.px;
        let cursor_text = palette.cursor_text.unwrap_or(default_bg);
        let selection_text = palette.selection_text;
        let min_contrast = self.config.terminal.minimum_contrast_ratio;
        let under_y = (m.baseline + (m.h - m.baseline) * 0.35).round().min(m.h - thin);
        let ligatures = self.config.terminal.ligatures;
        let mut ink_start = 0;
        let mut mark_ends = self.frame_cells.mark_ends.iter();
        let mut marks_start = 0;
        let mut run = std::mem::take(&mut self.frame_cells.run);
        let mut contrast = None;
        let fonts: [FontStyle; 4] = std::array::from_fn(|i| FontStyle { ligatures, ..FontStyle::new(FontFamily::Mono, px, i & 1 != 0).italic(i & 2 != 0) });
        for (line,row) in cache.rows.iter_mut().enumerate() {
            if !row.dirty {
                if compare { ink_start = row.ink_end; }
                g.dl.instances.extend_from_slice(&row.text);
                continue;
            }
            let start = g.dl.instances.len();
            let deferrals = g.glyph_deferrals();
            let mut decorations = std::mem::take(&mut row.decorations);
            decorations.clear();
            let mut ranges = row.ranges();
            let ink = &self.frame_cells.ink[ink_start..row.ink_end];
            ink_start = row.ink_end;
            for v in ink {
                let flags = v.flags;
                let (mut fg, bg) = (v.fg, v.bg);
                let marks = if v.has_marks {
                    let end = *mark_ends.next().unwrap();
                    let marks = &self.frame_cells.marks[marks_start..end];
                    marks_start = end;
                    marks
                } else { &[] };
                if v.selected {
                    if let Some(st) = selection_text {
                        fg = st;
                    }
                }
                let at_cursor = block && line == cursor.line && v.col == cursor.col;
                if at_cursor {
                    fg = crate::theme::mix(fg, cursor_text, cursor_alpha);
                }
                let x = ox + v.col as f32 * m.w;
                let y = oy + line as f32 * m.h;
                let masked = ranges.masked(v.col);
                let c = if masked { '•' } else { v.c };
                if (c != ' ' || !marks.is_empty()) && c != aster_vt::IMAGE_PLACEHOLDER && c != '\t' && !flags.contains(Flags::HIDDEN) {
                    let mut backdrop = if v.selected { selection_bg } else { bg };
                    if let Some(current) = ranges.matched(v.col) {
                        backdrop = if current { selection_bg } else { crate::theme::mix(backdrop, theme.search_match, 0x58 as f32 / 255.0) };
                    }
                    let backdrop = if at_cursor { crate::theme::mix(backdrop, cursor_color, cursor_alpha) } else { backdrop };
                    let ink = rgb(contrasted(&mut contrast, fg, backdrop, min_contrast));
                    if ligatures && aster_gfx::boxdraw::is_procedural(c) {
                        run.flush(g);
                    }
                    let width = if flags.contains(Flags::WIDE_CHAR) { 2.0 * m.w } else { m.w };
                    if !g.cell_box(x, y, c, width as u32, m.h as u32, ink) {
                        let font = fonts[usize::from(flags.contains(Flags::BOLD)) | usize::from(flags.contains(Flags::ITALIC)) << 1];
                        let paint = RunPaint { blend, font, ink, background: backdrop, flags: flags - (Flags::WIDE_CHAR | Flags::WRAPLINE), selected: v.selected, cursor: at_cursor };
                        if self.config.font.fit_icons && aster_gfx::icon_fit::is_icon(c) {
                            run.flush(g);
                            let start = g.dl.instances.len();
                            run.append(g, (v.c, marks), x, y + m.baseline, width, paint);
                            run.flush(g);
                            let two = v.two;
                            aster_gfx::icon_fit::fit_glyphs(&mut g.dl.instances[start..], Rect::new(x,y,m.w,m.h), two);
                        } else if masked {
                            run.flush(g);
                            let start = g.dl.instances.len();
                            g.cell(x, y + m.baseline, c, font, ink);
                            blend.apply(&mut g.dl.instances[start..], rgb(backdrop));
                        }
                        else { run.append(g, (v.c, marks), x, y + m.baseline, width, paint); }
                    }
                }
                if flags.intersects(Flags::ALL_UNDERLINES | Flags::STRIKEOUT) {
                    let span = if flags.contains(Flags::WIDE_CHAR) { 2.0 } else { 1.0 };
                    let w = m.w * span;
                    let ucolor = v.underline.unwrap_or(fg);
                    crate::row_cache::decorate(&mut decorations, (x, y, w, flags, ucolor, fg));
                }
            }
            run.flush(g);
            row.retry = g.glyph_deferrals() != deferrals;
            row.decorations = decorations;
            if cache_enabled {
                row.cache_text(&g.dl.instances[start..]);
            } else {
                row.cache_text(&[]);
            }
        }
        run.recycle();
        self.frame_cells.run = run;
        g.dl.terminals.push(terminal_from..g.dl.instances.len());
        if let Some((row, col)) = copy_cursor {
            let r = Rect::new(ox + col as f32 * m.w, oy + row as f32 * m.h, m.w, m.h);
            g.dl.rect(r, theme.accent.alpha(0x50));
            g.dl.outline(r, theme.accent, 0.0, (1.0 * self.scale).round().max(1.0));
        }
        for &(x, y, w, flags, ucolor, fg) in cache.rows.iter().flat_map(|row| &row.decorations) {
            let uy = y + under_y;
            if flags.contains(Flags::UNDERCURL) {
                let band = (3.0 * dpi).round().max(3.0);
                g.dl.undercurl(Rect::new(x, uy - band / 2.0, w, band), rgb(ucolor), thin);
            } else if flags.contains(Flags::DOUBLE_UNDERLINE) {
                g.dl.rect(Rect::new(x, uy - thin, w, thin), rgb(ucolor));
                g.dl.rect(Rect::new(x, uy + thin, w, thin), rgb(ucolor));
            } else if flags.contains(Flags::DOTTED_UNDERLINE) || flags.contains(Flags::DASHED_UNDERLINE) {
                let dash = if flags.contains(Flags::DOTTED_UNDERLINE) { thin } else { (3.0 * dpi).round() };
                let mut dx = 0.0;
                while dx < w {
                    g.dl.rect(Rect::new(x + dx, uy, dash.min(w - dx), thin), rgb(ucolor));
                    dx += dash * 2.0;
                }
            } else if flags.contains(Flags::UNDERLINE) {
                g.dl.rect(Rect::new(x, uy, w, thin), rgb(ucolor));
            }
            if flags.contains(Flags::STRIKEOUT) {
                g.dl.rect(Rect::new(x, y + (m.baseline * 0.62).round(), w, thin), rgb(fg));
            }
        }
        cache.finish_frame(self.resizing);
        self.panes.get_mut(&id).unwrap().row_cache = cache;
        self.frame_cells.finish_pane(id, compare, &mut g.dl.instances);
        if let Some(link) = self.hover_link.as_ref().filter(|l| l.pane == id) {
            for &(line, start, end) in &link.segments {
                let x = ox + start as f32 * m.w;
                let w = (end.saturating_sub(start)) as f32 * m.w;
                g.dl.rect(Rect::new(x, oy + line as f32 * m.h + under_y, w, thin), theme.accent);
            }
        }
        if typing && !self.preedit.is_empty() {
            let style = FontStyle::new(FontFamily::Mono, px, false);
            let w = g.measure(&self.preedit.text, style);
            let r = Rect::new(cr.x, cr.y, w.max(m.w), m.h);
            g.dl.rect(r, theme.surface);
            g.text(r.x, r.y + m.baseline, &self.preedit.text, style, theme.foreground, f32::MAX);
            g.dl.rect(Rect::new(r.x, r.y + under_y, w, thin), theme.foreground);
        }
        if let Some(bar) = scrollbar {
            let thumb = bar.thumb(scroll);
            let hot = bar.track.contains(self.layer_mouse(Owner::Base).0, self.layer_mouse(Owner::Base).1) || matches!(self.drag, Drag::TerminalScrollbar { pane, .. } if pane == id);
            if hot {
                g.dl.round_rect(bar.track, theme.overlay.alpha(0xA0), bar.track.w / 2.0);
            }
            g.dl.round_rect(thumb, theme.text_dim.alpha(if hot { 0xD0 } else { 0x90 }), thumb.w / 2.0);
        }
        if let Some(blocks) = blocks {
            for (strip, ink) in blocks.strips { g.dl.rect(strip, ink); }
            if let Some((track, index, total)) = blocks.ticks {
                let cache = &mut self.panes.get_mut(&id).unwrap().decoration_text;
                for tick in cache.ticks.update(track, &index, None, total) {
                    g.dl.rect(tick.rect, crate::command_blocks::status_color(Some(1)));
                }
            }
            if let Some(r) = blocks.header {
                let font = FontStyle::new(FontFamily::Mono, px, false);
                let pane = self.panes.get_mut(&id).unwrap();
                let text = &pane.decoration_text;
                let pad = 5.0 * s;
                let detail_width = g.measure(&text.detail, font).min(r.w * 0.5);
                let detail_x = r.right() - detail_width - pad;
                g.dl.rect(r, theme.surface);
                g.dl.rect(Rect::new(r.x, r.bottom()-s, r.w, s), theme.divider);
                let title = match self.secret_patterns.as_ref().filter(|_| screen_mask) {
                    Some(patterns) => pane.screen_mask.sticky_text(&text.title, patterns),
                    None => &text.title,
                };
                g.text(r.x + pad, r.y + m.baseline, title, font, theme.text, (detail_x - r.x - pad*2.0).max(0.0));
                g.text(detail_x, r.y + m.baseline, &text.detail, font, theme.text_dim, detail_width);
            }
            if let Some(r) = blocks.chip {
                g.dl.round_rect(r, theme.overlay, 5.0*s);
                g.dl.outline(r, theme.accent, 5.0*s, s.max(1.0));
                centered(g, r, crate::i18n::t("New output"), FontStyle::new(FontFamily::Ui, 12.0*s, false), theme.text);
            }
        }
        g.dl.set_clip(None);
        if let Some([enable, skip]) = self.nested_chip(id, inner, m.h, s) {
            for (r, label, border) in [(enable, crate::i18n::t("Enable shell integration here"), theme.accent), (skip, crate::i18n::t("Don't ask for this host"), theme.overlay_border)] {
                g.dl.round_rect(r, theme.overlay, 4.0*s);
                g.dl.outline(r, border, 4.0*s, s.max(1.0));
                centered(g, r, label, FontStyle::new(FontFamily::Ui, 12.0*s, false), theme.text);
            }
        }
        if let Some((r, text)) = self.correction_chip(id, inner, m.h, s) {
            let text = if screen_mask { self.secret_patterns.as_ref().unwrap().redact(text) } else { text.to_owned() };
            let label = tf("Did you mean {command}?", &[("command", &text)]);
            g.dl.round_rect(r, theme.overlay, 4.0*s);
            g.dl.outline(r, theme.accent, 4.0*s, s.max(1.0));
            centered(g, r, &label, FontStyle::new(FontFamily::Ui, 12.0*s, false), theme.text);
        }
        if let Some(time) = stamp {
            self.draw_hint(g, rect, &tf("Rewind · {seconds}s ago", &[("seconds", &time.elapsed().as_secs().to_string())]), false);
        } else if typing {
            self.text_caret.set(Some(cr));
        }
        if self.pointer_layer == Owner::Base && self.drag == Drag::None {
            let columns = (rect.w / m.w.max(1.0)).ceil() as usize + 8;
            let secret = self.hovered_secret(self.layer_mouse(Owner::Base), self.mouse_mods.ctrl).filter(|(pane, _)| *pane == id).map(|(_, text)| display_prefix(text, columns).into_owned());
            let link = self.hover_link.as_ref().filter(|link| self.config.terminal.link_tooltip && link.pane == id);
            let tooltip = secret.or_else(|| link.map(|link| display_prefix(self.panes.get_mut(&id).unwrap().decoration_text.tooltip(&link.target, self.secret_patterns.as_deref()), columns).into_owned()));
            if let Some(text) = tooltip.as_deref() {
                let scale = self.ui();
                let style = FontStyle::new(FontFamily::Ui, 12.0 * scale, false);
                let pad = 7.0 * scale;
                let width = (g.measure(text, style) + 2.0 * pad).ceil().min(rect.w);
                let height = (24.0 * scale).min(rect.h);
                let x = (self.layer_mouse(Owner::Base).0 + pad).min(rect.right() - width).max(rect.x);
                let below = self.layer_mouse(Owner::Base).1 + 18.0 * scale;
                let y = if below + height <= rect.bottom() { below } else { (self.layer_mouse(Owner::Base).1 - pad - height).max(rect.y) };
                let tip = Rect::new(x.round(), y.round(), width, height);
                g.dl.round_rect(tip, theme.overlay, 4.0 * scale);
                g.dl.outline(tip, theme.overlay_border, 4.0 * scale, scale);
                let base = baseline(g, tip, style);
                g.text(tip.x + pad, base, text, style, theme.text, (width - 2.0 * pad).max(0.0));
            }
        }
    }

    fn draw_pane_header<B: TextBackend>(&mut self, g: &mut Gfx<B>, id: PaneId, rect: Rect, focused: bool, show_busy: bool, now: Instant) {
        let header = self.pane_header(id, rect);
        let s = self.ui();
        let theme = self.theme;
        let checking = self.pane_profile_probe.as_ref().is_some_and(|probe| probe.pane == id);
        let busy = show_busy && (self.pane_connecting(id) || checking);
        let toolbar = self.ssh_toolbar(id, rect);
        let open = toolbar.is_some();
        let animate = self.animations();
        let slides = self.panel_motion.headers.entry(id).or_default();
        let height = slides.title.update((header.h > 0.0).then_some((header.h, ())), animate, now, &mut self.motion);
        let toolbar_height = slides.toolbar.update(toolbar.map(|toolbar| (header.h, toolbar)), animate, now, &mut self.motion);
        let floating_busy = busy && (header.h <= 0.0 || header.w <= 0.0) && rect.w >= 28.0 * s && rect.h >= 24.0 * s;
        if floating_busy {
            let area = Rect::new(rect.right() - 25.0 * s, rect.y + 3.0 * s, 22.0 * s, 20.0 * s);
            g.dl.round_rect(area, theme.overlay, 4.0 * s);
            draw_busy_spinner(&mut g.dl, &mut self.busy, area, s, theme.accent);
        }
        let Some((full, ())) = slides.title.content else { return };
        if header.w <= 0.0 || height <= 0.0 { return; }
        let toolbar = slides.toolbar.content;
        let rerun = self.task_rerun_button(id, rect);
        let shell = self.task_shell_button(id, rect);
        let inspection = self.inspector_buttons(id, rect);
        let macro_chip = self.macro_chip(id, rect);
        let title_right = macro_chip.map(|r| r.x).or_else(|| inspection.map(|buttons| buttons[0].x).or_else(|| toolbar.filter(|_| open).map(|(_, toolbar)| toolbar.left()).or_else(|| shell.or(rerun).map(|button| button.x))));
        let header = Rect::new(header.x, header.y, header.w, full);
        let from = g.dl.instances.len();
        let chip = if focused && self.tab_bar_hidden() && self.key_table.is_some() {
            let end = title_right.unwrap_or(header.right());
            let w = (140.0 * s).min((end - header.x).max(0.0) * 0.45);
            Some(Rect::new(end - w, header.y, w, header.h))
        } else { None };
        self.draw_pane_title(g, id, header, focused, chip.map(|r| r.x).or(title_right), busy && !floating_busy);
        if let (Some(r), Some(run)) = (macro_chip, &self.running_macro) {
            g.dl.round_rect(r, theme.surface, 4.0 * s);
            centered(g, r, &format!("{}  ×", run.label()), FontStyle::new(FontFamily::Ui, 11.5 * s, false), theme.text);
        }
        if let Some(chip) = chip { self.draw_table_chip(g, chip); }
        let inspection = inspection.map(|[record, export]| [(record, if self.inspector_recording(id) { t("Stop recording") } else { t("Record raw output") }), (export, t("Export recording"))]);
        for (button, label) in rerun.map(|b| (b, t("Rerun task"))).into_iter().chain(shell.map(|b| (b, t("Open shell here")))).chain(inspection.into_iter().flatten()) {
            let style = FontStyle::new(FontFamily::Ui, (11.5 * s).round(), false);
            let hovered = button.contains(self.layer_mouse(Owner::Base).0, self.layer_mouse(Owner::Base).1);
            g.dl.round_rect(button, if hovered { theme.button_hover } else { theme.surface }, 4.0 * s);
            g.dl.outline(button, if hovered { theme.accent } else { theme.overlay_border }, 4.0 * s, s.round().max(1.0));
            centered(g, button, label, style, theme.text);
        }
        let shown = Rect::new(header.x, header.y, header.w, height);
        if height < full {
            g.dl.shift(from, 0.0, height - full);
            g.dl.confine(from, shown);
        }
        if let Some((full, toolbar)) = toolbar.filter(|_| toolbar_height > 0.0) {
            let from = g.dl.instances.len();
            g.dl.set_clip(Some(header));
            self.draw_ssh_toolbar(g, id, &toolbar, open);
            g.dl.set_clip(None);
            if toolbar_height < full {
                g.dl.shift(from, 0.0, toolbar_height - full);
            }
            g.dl.confine(from, shown);
        }
    }

    fn draw_pane_title<B: TextBackend>(&mut self, g: &mut Gfx<B>, id: PaneId, header: Rect, focused: bool, title_right: Option<f32>, busy: bool) {
        let Some(pane) = self.panes.get(&id) else { return };
        let s = self.ui();
        let theme = self.theme;
        let ui = FontStyle::new(FontFamily::Ui, (11.5 * s).round(), false);
        let line = (1.0 * s).round().max(1.0);
        let right = title_right.unwrap_or_else(|| header.right());
        let field = Rect::new(header.x, header.y, right - header.x, header.h).inset((5.0 * s).round(), (2.0 * s).round());
        let x = field.x + (4.0 * s).round();
        let y = baseline(g, header, ui);
        g.dl.set_clip(Some(header));
        g.dl.rect(header, theme.surface);
        g.dl.rect(Rect::new(header.x, header.bottom() - line, header.w, line), theme.divider);
        let edit = self.pane_rename.as_ref().filter(|edit| edit.pane == id);
        if let Some(edit) = edit {
            let radius = (4.0 * s).round();
            g.dl.round_rect(field, theme.tab_active, radius);
            g.dl.outline(field, theme.accent, radius, line);
            let width = (field.right() - x - 4.0 * s).max(0.0);
            let empty = edit.text.is_empty() && self.preedit.is_empty();
            let w = self.field_text(g, Some(Field::Pane(id)), Rect::new(x, field.y, width, field.h), &edit.text, y, ui);
            let w = if empty {
                g.text(x, y, t("Pane name"), ui, theme.text_dim, width);
                0.0
            } else { w };
            let caret = Rect::new(x + w.min(width), field.y + 2.0 * line, line, (field.h - 4.0 * line).max(0.0));
            g.dl.rect(caret, theme.accent);
        } else {
            let title = pane.name.as_deref().or(pane.title.as_deref()).unwrap_or(&pane.profile.name);
            let mut x = if self.layout.stack_headers.iter().any(|(pane, _)| *pane == id) { stack_title_start(g, header, &pane.profile, s) } else { x };
            if pane.read_only && right - x > 14.0 * s {
                centered(g, Rect::new(x, header.y, 14.0*s, header.h), "\u{E72E}", FontStyle::new(FontFamily::Icons, (13.0*s).round(), false), theme.accent);
                x += (19.0*s).round();
            }
            if pane.logging && right - x > 40.0 * s {
                let w = g.measure(t("Logging"), ui) + 10.0 * s;
                let badge = Rect::new(x, header.y + 3.0 * s, w, (header.h - 6.0 * s).max(0.0));
                g.dl.round_rect(badge, theme.overlay, 4.0 * s);
                centered(g, badge, t("Logging"), ui, theme.accent);
                x += w + 6.0 * s;
            }
            if let Some(state) = pane.status.state.filter(|_| right - x >= 15.0*s) {
                draw_program_state(&mut g.dl, &mut self.busy, state, Rect::new(x, header.y, 12.0*s, header.h), s, theme.accent);
                x += (17.0*s).round();
            } else if busy && right - x >= 15.0 * s {
                let area = Rect::new(x, header.y, 12.0 * s, header.h);
                draw_busy_spinner(&mut g.dl, &mut self.busy, area, s, theme.accent);
                x += (17.0 * s).round();
            }
            let w = g.text(x, y, title, ui, if focused { theme.text } else { theme.text_dim }, (right - x - 8.0 * s).max(0.0));
            let w = if pane.tab_rule.header.is_empty() { w } else {
                let gap = (10.0 * s).round();
                w + gap + g.text(x + w + gap, y, &pane.tab_rule.header, ui, theme.text_dim, (right - x - w - gap - 8.0 * s).max(0.0))
            };
            if let Some(git) = self.pane_git(id) {
                let gx = x + w + (10.0 * s).round();
                if right - gx > 40.0 * s {
                    g.text(gx, y, &git.label(), ui, theme.text_dim, (right - gx - 8.0 * s).max(0.0));
                }
            }
        }
        g.dl.set_clip(None);
    }

    fn draw_quick_selection<B: TextBackend>(&self, g: &mut Gfx<B>) {
        let Some(selection) = self.quick_selection.as_ref() else { return };
        let Some((_, pane)) = self.layout.panes.iter().find(|(id, _)| *id == selection.pane) else { return };
        let Some(metrics) = self.metrics else { return };
        let s = self.ui();
        let pane = self.pane_terminal_rect(selection.pane, *pane);
        let inner = pane_inner_with(pane, s, &self.config.terminal);
        g.dl.rect(pane, self.theme.background.alpha(76));
        let title = if selection.open { t("Type a label to open · Esc to cancel") } else { t("Type a label to copy · Esc to cancel") };
        self.draw_hint(g, pane, title, false);
        let font = FontStyle::new(FontFamily::Ui, (11.5 * s).round(), true);
        let h = metrics.h.max(14.0 * s);
        g.dl.set_clip(Some(pane));
        for target in selection.targets.iter().filter(|target| target.label.starts_with(&selection.prefix)) {
            let w = (g.measure(&target.label, font) + 9.0 * s).round();
            let x = (inner.x + target.column as f32 * metrics.w).min((pane.right() - w).max(pane.x));
            let y = (inner.y + target.line as f32 * metrics.h).min((pane.bottom() - h).max(pane.y));
            let rect = Rect::new(x, y, w, h);
            g.dl.round_rect(rect, self.theme.accent, 3.0 * s);
            centered(g, rect, &target.label, font, self.theme.on_accent);
        }
        g.dl.set_clip(None);
    }

    fn compose_field<B: TextBackend>(&self, g: &mut Gfx<B>, field: Option<(Field, &str)>, bounds: Rect, end: f32, y: f32, font: FontStyle) -> f32 {
        if field.is_none() || self.active_field() != field { return end; }
        self.compose_text(g, bounds, end, y, font)
    }

    fn compose_text<B: TextBackend>(&self, g: &mut Gfx<B>, bounds: Rect, end: f32, y: f32, font: FontStyle) -> f32 {
        let mut end = end;
        if !self.preedit.is_empty() {
            let text = &self.preedit.text;
            let line = self.ui().round().max(1.0);
            let width = g.measure(text, font);
            let head = g.measure(&text[..self.preedit.cursor.unwrap_or(text.len())], font);
            let mut start = end.min(bounds.w - width - 2.0 * line).max(0.0);
            if head > bounds.w - 2.0 * line { start = bounds.w - 2.0 * line - head; }
            let first = g.dl.instances.len();
            g.dl.rect(Rect::new(bounds.x + start, bounds.y, width, bounds.h), self.theme.surface);
            g.text(bounds.x + start, y, text, font, self.theme.text, width + 1.0);
            g.dl.rect(Rect::new(bounds.x + start, (y + 2.0 * line).min(bounds.bottom() - line), width, line), self.theme.text);
            g.dl.confine(first, bounds);
            end = start + head;
        }
        self.text_caret.set(Some(Rect::new(bounds.x + end.clamp(0.0, bounds.w), bounds.y, self.ui().round().max(1.0), bounds.h)));
        end
    }

    fn field_text<B: TextBackend>(&self, g: &mut Gfx<B>, field: Option<Field>, bounds: Rect, text: &str, y: f32, font: FontStyle) -> f32 {
        let end = self.field_content(g, field, bounds, text, y, font);
        self.compose_field(g, field.map(|field| (field, text)), bounds, end, y, font)
    }

    fn field_content<B: TextBackend>(&self, g: &mut Gfx<B>, field: Option<Field>, bounds: Rect, text: &str, y: f32, font: FontStyle) -> f32 {
        let Some(field) = field.filter(|f| self.primary.enabled || matches!(f, Field::FilePrompt(_))) else {
            return g.text(bounds.x, y, text, font, self.theme.text, bounds.w);
        };
        let positions = self.primary.positions(field, text).or_else(|| matches!(field, Field::FilePrompt(_)).then_some((text.len(), text.len())));
        if let Some(window) = self.primary.windows.borrow_mut().window(g, field, bounds, text, font, positions) {
            self.primary.layout.borrow_mut().push(window.layout);
            let visible = &text[window.range];
            let Some((start, end)) = window.selection else { return g.text(bounds.x, y, visible, font, self.theme.text, bounds.w) };
            let first = g.dl.instances.len();
            if start != end {
                g.dl.rect(Rect::new(start.min(end), bounds.y + 2.0, (end - start).abs(), (bounds.h - 4.0).max(0.0)), self.theme.selection);
            }
            g.text(window.x, y, visible, font, self.theme.text, f32::MAX);
            g.dl.confine(first, bounds);
            return end - bounds.x;
        }
        let width = g.measure(text, font);
        let caret = positions.map(|(_, cursor)| g.caret_x(text, font, cursor));
        let offset = caret.map_or(0.0, |x| (x - bounds.w + 2.0).max(0.0));
        let origin = bounds.x - offset;
        let shaped = g.shape(text, font);
        let mut stops: Vec<_> = shaped.glyphs.iter().map(|glyph| (glyph.cluster as usize, origin + glyph.x)).collect();
        stops.push((text.len(), origin + width));
        self.primary.layout.borrow_mut().push(FieldLayout { field, bounds, text: text.into(), stops, ordered: None });
        let Some((anchor, cursor)) = positions else { return g.text(bounds.x, y, text, font, self.theme.text, bounds.w) };
        let first = g.dl.instances.len();
        let start = g.caret_x(text, font, anchor);
        let end = g.caret_x(text, font, cursor);
        if start != end {
            g.dl.rect(Rect::new(origin + start.min(end), bounds.y + 2.0, (end - start).abs(), (bounds.h - 4.0).max(0.0)), self.theme.selection);
        }
        g.text(origin, y, text, font, self.theme.text, width + 1.0);
        g.dl.confine(first, bounds);
        end - offset
    }
}

#[cfg(test)]
#[path = "../test/view.rs"]
mod tests;
