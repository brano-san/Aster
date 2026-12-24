use crate::pointer::Owner;
use crate::app::{App, Drag, Effect, Metrics};
use crate::hover::{fill as hover_fill, opacity, TabHover};
use crate::i18n::{t, tf};
use crate::input::HitArea;
use crate::overlay::{Overlay, OverlayKind, VISIBLE};
use crate::busy::{Busy, ProgressBar};
use crate::layers::Layer;
use crate::motion::{POP, TOAST_IN, TOAST_OUT, UNFOLD};
use crate::panes::PaneId;
use crate::primary_selection::{Field, FieldLayout};
use crate::tab_motion::{StripFrame, TabGhost};
use crate::theme::color;
use aster_gfx::render::{Color, Rect};
use aster_gfx::text::{FontFamily, FontStyle, Gfx, TextBackend};
use aster_vt::{CursorShape, Flags, ProgramState, Rgb, Size};
use std::time::Instant;

pub use crate::tabs::{bare_chrome, chrome, Chrome, TabSlot, TAB_H};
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
const G_SETTINGS: &str = "\u{E713}";
const G_MIN: &str = "\u{E921}";
const G_MAX: &str = "\u{E922}";
const G_RESTORE: &str = "\u{E923}";

#[derive(Clone, Copy)]
enum ProfileFieldControl {
    Text,
    ReadOnly,
    Choice { editable: bool, expanded: bool },
    Picker,
}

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

fn draw_waiting_ring(dl: &mut aster_gfx::render::DrawList, area: Rect, scale: f32, ink: Color) {
    if area.w.min(area.h) >= 8.0 * scale {
        spinner(dl, area, 0.0, scale, ink);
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

fn card_lines(rows: &std::collections::BTreeMap<usize, Vec<String>>, item: usize) -> &[String] {
    rows.get(&item).map_or(&[], Vec::as_slice)
}

fn card_title<B: TextBackend>(g: &mut Gfx<B>, card: Rect, s: f32, (x, width): (f32, f32), (names, details): (&[String], usize), font: FontStyle, ink: Color) -> f32 {
    let line = (crate::settings::NAME_LINE * s).round();
    let content = (crate::settings::NAME_LINE * names.len().max(1) as f32 + crate::settings::HINT_LINE * details as f32) * s;
    let top = card.y + ((card.h - content) / 2.0).round();
    for (k, name) in names.iter().enumerate() {
        let r = Rect::new(x, top + k as f32 * line, width, line);
        let y = baseline(g, r, font);
        g.text(x, y, name, font, ink, width);
    }
    top + names.len().max(1) as f32 * line
}

fn setting_card<B: TextBackend>(g: &mut Gfx<B>, card: Rect, theme: crate::theme::Theme, s: f32, hover: Option<Color>, pressed: bool, focused: bool) {
    let radius = (crate::settings::CARD_RADIUS * s).round();
    let line = (1.0 * s).round().max(1.0);
    g.dl.round_rect(card, theme.overlay, radius);
    if pressed {
        g.dl.round_rect(card, theme.button_press, radius);
    } else if let Some(fill) = hover {
        g.dl.round_rect(card, fill, radius);
    }
    if focused {
        g.dl.outline(card, theme.accent, radius, 2.0 * line);
    } else {
        g.dl.outline(card, theme.overlay_border, radius, line);
    }
}

fn control_box<B: TextBackend>(g: &mut Gfx<B>, rect: Rect, theme: crate::theme::Theme, s: f32, hovered: bool, active: bool) {
    let radius = (4.0 * s).round();
    let line = (1.0 * s).round().max(1.0);
    g.dl.round_rect(rect, theme.overlay, radius);
    g.dl.round_rect(rect, if hovered { theme.button_press } else { theme.button_hover }, radius);
    g.dl.outline(rect, if active { theme.accent } else { theme.overlay_border }, radius, line);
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

pub struct OverlayGeometry {
    pub frame: Rect,
    pub input: Rect,
    pub list: Rect,
    pub items: Vec<(usize, Rect)>,
    pub headers: Vec<(String, Rect)>,
    pub dividers: Vec<Rect>,
}

pub fn overlay_geometry(app: &App, o: &Overlay) -> OverlayGeometry {
    if o.kind.scrolls_smoothly() {
        let layout = crate::overlay_list::OverlayList::cached(app.chrome.content, app.ui(), o, o.tab_anchor(app.chrome.tab_menu));
        return layout.geometry(layout.target(o));
    }
    let s = app.ui();
    let content = app.chrome.content;
    let profiles = o.kind.is_profile_picker();
    let width = (if profiles { 520.0 } else { 560.0 } * s).min((content.w - 32.0 * s).max(200.0 * s)).min(content.w).round();
    let x = (content.x + (content.w - width) / 2.0).round();
    let y = content.y + (10.0 * s).round();
    let input_h = (if profiles { 44.0 } else { 40.0 } * s).round();
    let item_h = (if profiles { 34.0 } else { 30.0 } * s).round();
    let header_h = (30.0 * s).round();
    let pad = (6.0 * s).round();
    let n = o.shown.len().min(VISIBLE);
    let input = Rect::new(x, y, width, input_h);
    let mut cursor = y + input_h + pad;
    let mut items = Vec::new();
    let mut headers = Vec::new();
    let mut dividers = Vec::new();
    for k in 0..n {
        let position = o.scroll + k;
        if let Some(title) = o.header_before(position) {
            headers.push((title.to_owned(), Rect::new(x + pad, cursor, width - 2.0 * pad, header_h)));
            cursor += header_h;
        } else if k > 0 && o.items[o.shown[position].0].group.is_empty() && !o.items[o.shown[position - 1].0].group.is_empty() {
            let gap = (12.0 * s).round();
            dividers.push(Rect::new(x + pad, cursor + (gap / 2.0).round(), width - 2.0 * pad, (1.0 * s).round().max(1.0)));
            cursor += gap;
        }
        items.push((position, Rect::new(x + pad, cursor, width - 2.0 * pad, item_h)));
        cursor += item_h;
    }
    if n == 0 {
        cursor += item_h;
    }
    let frame = Rect::new(x, y, width, cursor + pad - y);
    let list = Rect::new(x, input.bottom(), width, (frame.bottom() - input.bottom()).max(0.0));
    OverlayGeometry { frame, input, list, items, headers, dividers }
}

pub(crate) fn output_filter_buttons(input: Rect, scale: f32) -> [Rect; 2] {
    let w = (90.0 * scale).min(input.w * 0.21);
    let pad = 4.0 * scale;
    std::array::from_fn(|i| Rect::new(input.right() - (2 - i) as f32 * (w + pad), input.y + pad, w, input.h - 2.0 * pad))
}

pub(crate) fn presented_overlay(app: &App, o: &Overlay) -> OverlayGeometry {
    if o.kind.scrolls_smoothly() {
        let layout = crate::overlay_list::OverlayList::cached(app.chrome.content, app.ui(), o, o.tab_anchor(app.chrome.tab_menu));
        layout.geometry(app.list_motion.overlay.presented(layout.target(o), layout.max))
    } else { overlay_geometry(app, o) }
}

pub fn overlay_hit(app: &App, o: &Overlay, x: f32, y: f32) -> Option<Option<usize>> {
    let geo = presented_overlay(app, o);
    if !geo.frame.contains(x, y) {
        return None;
    }
    Some(overlay_row_at(&geo, (x, y)).filter(|&(i, r)| {
        let item = &o.items[o.shown[i].0];
        !matches!(o.kind, OverlayKind::SshPorts(_)) || item.badge.is_empty() || crate::ssh_toolbar::forward_action_rect(r, app.ui()).contains(x, y)
    }).map(|(i, _)| i))
}

fn overlay_row_at(geo: &OverlayGeometry, (x, y): (f32, f32)) -> Option<(usize, Rect)> {
    if !geo.list.contains(x, y) { return None; }
    geo.items.iter().find(|(_, r)| r.contains(x, y)).copied()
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

    fn draw_sliding_sidebar<B: TextBackend>(&mut self, g: &mut Gfx<B>, width: f32, now: Instant, controls: &mut crate::control_motion::Frame<'_>) {
        let Some((full, mut rect)) = self.panel_motion.sidebar.content else {
            self.hover_state.profiles = Default::default();
            return;
        };
        let open = self.sidebar_geometry().is_some();
        if !open {
            rect.x = self.chrome.content.x;
            rect.y = self.chrome.content.y;
            rect.h = self.chrome.content.h;
        }
        let from = g.dl.instances.len();
        let geo = self.sidebar_geometry_at(rect);
        let max = self.profile_sidebar.rows.len().saturating_sub(geo.visible()) as f32;
        self.profile_sidebar.scroll = self.profile_sidebar.scroll.min(max);
        let animate = self.animations();
        let scroll = self.list_motion.sidebar.sample(self.profile_sidebar.scroll, max, animate, now, &mut self.motion);
        let (mx, my) = self.layer_mouse(Owner::Base);
        let hot = if open { geo.hit_row(mx, my, scroll).filter(|&i| i < self.profile_sidebar.rows.len()) } else { None };
        self.motion |= self.hover_state.profiles.aim(hot, animate, now);
        self.draw_profile_sidebar(g, geo, (open, scroll), now, controls);
        if width <= 0.0 {
            g.dl.instances.truncate(from);
        } else if width < full {
            g.dl.shift(from, width - full, 0.0);
            g.dl.confine(from, Rect::new(rect.x, rect.y, width, rect.h));
        }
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

    fn draw_workspace_panel<B: TextBackend>(&self, g: &mut Gfx<B>) {
        use crate::workspace_panel::Target;
        let rect = self.chrome.workspaces;
        if rect.w == 0.0 { return; }
        let geo = self.sidebar_geometry_at(rect);
        let (scroll, rows) = self.workspace_window(geo.visible());
        let s = self.ui();
        let theme = self.theme;
        let ui = FontStyle::new(FontFamily::Ui, (12.0 * s).round(), false);
        let bold = FontStyle::new(FontFamily::Ui, ui.px(), true);
        g.dl.set_clip(Some(rect));
        g.dl.rect(rect, theme.surface);
        let y = baseline(g, geo.filter, bold);
        g.text(geo.filter.x, y, t("Workspaces"), bold, theme.text, geo.filter.w);
        g.dl.rect(Rect::new(rect.right() - s, rect.y, s, rect.h), theme.overlay_border);
        for (i, row) in rows.iter().enumerate() {
            let r = geo.row(i + scroll, scroll as f32);
            let depth = match row.target { Target::Workspace => 0.0, Target::Tab(_) => 1.0, Target::Pane(..) => 2.0 };
            if row.active && depth == 2.0 { g.dl.round_rect(r, theme.tab_active, 4.0 * s); }
            else if r.contains(self.layer_mouse(Owner::Base).0, self.layer_mouse(Owner::Base).1) { g.dl.round_rect(r, theme.button_hover, 4.0 * s); }
            let mut x = r.x + (7.0 + 13.0 * depth) * s;
            if let Some(color) = row.color {
                g.dl.circle(Rect::new(x, r.y + r.h * 0.5 - 3.5 * s, 7.0 * s, 7.0 * s), Color::rgb(color));
                x += 12.0 * s;
            }
            if row.pinned {
                let mark = Rect::new(x, r.y, 13.0 * s, r.h);
                centered(g, mark, "◆", ui, theme.accent);
                x = mark.right() + 2.0 * s;
            }
            let font = if depth == 0.0 { bold } else { ui };
            let y = baseline(g, r, font);
            g.text(x, y, &row.title, font, if row.active || depth == 0.0 { theme.text } else { theme.text_dim }, (r.right() - x - 16.0 * s).max(0.0));
            if row.activity || row.needs_input { g.dl.circle(Rect::new(r.right() - 11.0 * s, r.y + r.h * 0.5 - 3.0 * s, 6.0 * s, 6.0 * s), if row.needs_input { Color::rgb(0xe0823d) } else { theme.accent }); }
        }
        g.dl.set_clip(None);
    }

    fn draw_snippets<B: TextBackend>(&self, g: &mut Gfx<B>) {
        let Some(geo) = self.snippet_geometry() else { return };
        let panel = self.snippet_panel.as_ref().unwrap();
        let s = self.ui();
        let theme = self.theme;
        let ui = FontStyle::new(FontFamily::Ui, (12.0 * s).round(), false);
        g.dl.set_clip(Some(geo.rect));
        g.dl.rect(geo.rect, theme.surface);
        g.dl.rect(Rect::new(geo.rect.x, geo.rect.y, s.max(1.0), geo.rect.h), theme.overlay_border);
        g.dl.round_rect(geo.filter, theme.overlay, 5.0 * s);
        let focused = panel.focus == crate::profile_sidebar::Focus::Filter;
        g.dl.outline(geo.filter, if focused { theme.accent } else { theme.overlay_border }, 5.0 * s, s.max(1.0));
        let x = geo.filter.x + 8.0 * s;
        let width = (geo.filter.w - 16.0 * s).max(0.0);
        let y = baseline(g, geo.filter, ui);
        if panel.query.is_empty() { g.text(x, y, t("Filter snippets"), ui, theme.text_dim, width); }
        let w = g.text(x, y, &panel.query, ui, theme.text, width);
        if focused { g.dl.rect(Rect::new(x + w, geo.filter.y + 6.0 * s, s.max(1.0), (geo.filter.h - 12.0 * s).max(0.0)), theme.accent); }
        for (i, name) in panel.names.iter().enumerate().skip(panel.scroll).take(geo.visible()) {
            #[cfg(test)]
            crate::settings::record_list_work(1, 0);
            let r = geo.row(i, panel.scroll as f32);
            if Some(i) == panel.selected && panel.focus == crate::profile_sidebar::Focus::Tree { g.dl.round_rect(r, theme.tab_active, 4.0 * s); }
            else if r.contains(self.layer_mouse(Owner::Base).0, self.layer_mouse(Owner::Base).1) { g.dl.round_rect(r, theme.button_hover, 4.0 * s); }
            let y = baseline(g, r, ui);
            g.text(r.x + 8.0 * s, y, name, ui, theme.text, (r.w - 16.0 * s).max(0.0));
        }
        if panel.names.is_empty() {
            let row = geo.row(0, 0.0);
            let text = if panel.query.is_empty() {
                format!("{}\n{}", t("No snippets yet"), tf("Select text in the terminal and run “{command}”", &[("command", t("Save selection as snippet"))]))
            } else { t("No snippets found").to_owned() };
            for (i, line) in wrapped_info(g, &text, ui, width).iter().enumerate() {
                let r = Rect::new(row.x, row.y + i as f32 * (19.0 * s).round(), row.w, row.h);
                let y = baseline(g, r, ui);
                g.text(x, y, line, ui, theme.text_dim, width);
            }
        }
        g.dl.set_clip(None);
    }

    fn draw_profile_sidebar<B: TextBackend>(&mut self, g: &mut Gfx<B>, geo: crate::profile_sidebar::Geometry, (open, scroll): (bool, f32), now: Instant, controls: &mut crate::control_motion::Frame<'_>) {
        use crate::profile_sidebar::Focus;
        use crate::profiles_page::TreeKind;
        let s = self.ui();
        let theme = self.theme;
        let (mx, my) = if open { self.layer_mouse(Owner::Base) } else { (-1.0, -1.0) };
        let line = (1.0 * s).round().max(1.0);
        let ui = FontStyle::new(FontFamily::Ui, (12.0 * s).round(), false);
        let bold = FontStyle::new(FontFamily::Ui, ui.px(), true);
        let radius = (5.0 * s).round();
        let visible = geo.visible();
        let max_scroll = self.profile_sidebar.rows.len().saturating_sub(visible);
        let browser = &self.profile_sidebar;
        let focused = open && browser.focus == Focus::Filter;
        g.dl.set_clip(Some(geo.rect));
        g.dl.rect(geo.rect, theme.surface);
        g.dl.round_rect(geo.filter, theme.overlay, radius);
        g.dl.outline(geo.filter, if focused { theme.accent } else { theme.overlay_border }, radius, line);
        let x = geo.filter.x + (8.0 * s).round();
        let y = baseline(g, geo.filter, ui);
        let width = (geo.filter.right() - x - 8.0 * s).max(0.0);
        let typing = focused && !self.top_layer().covers_panes();
        let empty = browser.query.is_empty() && !(typing && !self.preedit.is_empty());
        let w = if empty {
            g.text(x, y, t("Filter profiles"), ui, theme.text_dim, width);
            0.0
        } else {
            g.text(x, y, &browser.query, ui, theme.text, width)
        };
        let w = if typing { self.compose_text(g, Rect::new(x, geo.filter.y, width, geo.filter.h), w, y, ui) } else { w };
        let caret = focused.then(|| Rect::new(x + w.min(width), geo.filter.y + (8.0 * s).round(), line, (14.0 * s).round()));
        if let Some(caret) = caret {
            g.dl.rect(caret, theme.accent);
        }
        let resizing = matches!(self.drag, Drag::SidebarResize { .. });
        let divider = Rect::new(geo.rect.right() - line, geo.rect.y, line, geo.rect.h);
        g.dl.rect(divider, if resizing || geo.grip.contains(mx, my) { theme.accent } else { theme.divider });
        let list = geo.row_view();
        g.dl.set_clip(Some(list));
        let first = scroll.floor() as usize;
        for (position, row) in browser.rows.iter().enumerate().skip(first).take(visible + 1) {
            let r = geo.row(position, scroll);
            if r.y >= list.bottom() { break; }
            let selected = open && browser.selected == position && browser.focus != Focus::None;
            if selected {
                g.dl.round_rect(r, theme.accent.alpha(0x30), radius);
            } else if let Some(fill) = hover_fill(&self.hover_state.profiles, position, now, theme.button_hover) {
                g.dl.round_rect(r, fill, radius);
            }
            let x = r.x + 8.0 * s + row.indent(s).min((r.w - 44.0 * s).max(0.0));
            let end = r.right() - 7.0 * s;
            match &row.kind {
                TreeKind::Header(header) => {
                    let open = !browser.query.trim().is_empty() || !browser.collapsed.contains(header);
                    let angle = controls.angle(crate::control_motion::Control::Group(true, header.clone()), open);
                    g.dl.chevron((x + 4.0 * s, r.y + r.h * 0.5), 7.0 * s, angle, 1.5 * s, theme.text_dim);
                    let mut x = x + 16.0 * s;
                    if let Some(group) = header.group_index(&self.config.groups).map(|i| &self.config.groups[i]) {
                        x = self.draw_profile_group_mark(g, r, x, group, bold);
                    }
                    let y = baseline(g, r, bold);
                    g.text(x, y, header.label(&self.config.groups), bold, theme.text, (end - x).max(0.0));
                }
                TreeKind::Profile(i) => {
                    let profile = &browser.profiles[*i];
                    let badge = Rect::new(x, r.y + ((r.h - 16.0 * s) / 2.0).round(), (22.0 * s).round(), (16.0 * s).round());
                    draw_tab_badge(g, badge, &profile.badge, profile.tint, s);
                    let x = badge.right() + (7.0 * s).round();
                    let y = baseline(g, r, ui);
                    g.text(x, y, &profile.name, ui, theme.text, (end - x).max(0.0));
                }
                _ => {}
            }
        }
        if browser.rows.is_empty() && visible > 0 {
            let r = geo.row(0, scroll);
            let y = baseline(g, r, ui);
            g.text(x, y, t("Nothing matches the filter"), ui, theme.text_dim, width);
        }
        g.dl.set_clip(Some(geo.rect));
        if max_scroll > 0 && visible > 0 {
            let height = (geo.list.h * visible as f32 / browser.rows.len() as f32).max(12.0 * s);
            let y = (geo.list.y + (geo.list.h - height) * scroll / max_scroll as f32).round();
            g.dl.round_rect(Rect::new(geo.rect.right() - 4.0 * s, y, 2.0 * s, height), theme.text_dim.alpha(0x80), s);
        }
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

    fn draw_tab_bar<B: TextBackend>(&mut self, g: &mut Gfx<B>, maximized: bool, now: Instant, indicators: crate::tab_frame::Indicators) {
        let s = self.ui();
        let theme = self.theme;
        let c = &self.chrome;
        let ui = FontStyle::new(FontFamily::Ui, (12.5 * s).round(), false);
        let icons = FontStyle::new(FontFamily::Icons, (10.0 * s).round(), false);
        let (mx, my) = self.layer_mouse(Owner::Base);
        let radius = (8.0 * s).round();
        let hot = if c.plus.contains(mx, my) {
            Some(TabHover::Plus)
        } else if c.more.contains(mx, my) {
            Some(TabHover::More)
        } else if c.tab_menu.contains(mx, my) {
            Some(TabHover::Menu)
        } else if c.settings.contains(mx, my) {
            Some(TabHover::Settings)
        } else {
            c.tabs.iter().zip(&self.tabs).find(|(slot, _)| slot.rect.contains(mx, my)).map(|(slot, tab)| {
                if slot.close.contains(mx, my) { TabHover::Close(tab.key) } else { TabHover::Tab(tab.key) }
            })
        };
        let window_hot = self.hit_test(mx, my);
        let window_hot = matches!(window_hot, HitArea::Minimize | HitArea::Maximize | HitArea::Close).then_some(window_hot);
        let animate = self.animations();
        self.motion |= self.hover_state.tabs.aim(hot, animate, now);
        self.motion |= self.hover_state.window.aim(window_hot, animate, now);
        let bar = if c.tab_bar == c.caption { Rect::new(c.tab_bar.x, c.tab_bar.y, c.min.x, c.tab_bar.h) } else { c.tab_bar };
        let mut targets = std::mem::take(&mut self.tab_strip.positions);
        targets.clear();
        targets.extend(self.tabs.iter().zip(&c.tabs).map(|(tab, slot)| (tab.key, slot.rect)));
        let active = self.tabs.get(self.active).map(|tab| tab.key);
        let drag = match self.drag {
            Drag::Tab { index, grab, moved: true, .. } => self.tabs.get(index).map(|tab| {
                let at = if c.vertical { my - grab.1 } else { mx - grab.0 };
                (index, tab.key, at)
            }),
            _ => None,
        };
        self.tab_strip.floating.clear();
        let (lift, moving) = self.tab_strip.drag_lift(drag.map(|_| !c.tab_bar.contains(mx, my)), animate, now);
        self.motion |= moving;
        self.motion |= self.tab_strip.settle(&targets, active, drag.map(|(_, key, at)| (key, at)), StripFrame {
            bar, vertical: c.vertical, plus: c.plus, menu: c.tab_menu, animate, now,
        });
        self.tab_strip.positions = targets;
        let strip_start = g.dl.instances.len();
        for (r, ghost) in self.tab_strip.ghosts(now) {
            if r.w > 0.0 && r.h > 0.0 {
                g.dl.set_clip(Some(r));
                self.draw_tab_mark(g, r, ghost.color);
                if ghost.pinned {
                    self.draw_pinned_tab(g, r, ui, ghost, false, None);
                } else {
                    let x = r.x + (12.0 * s).round();
                    let y = baseline(g, r, ui);
                    g.text(x, y, &ghost.label, ui, theme.text_dim, (r.right() - x).max(0.0));
                }
            }
        }
        let active_dragged = drag.is_some_and(|(i, _, _)| i == self.active);
        if let Some(r) = self.tab_strip.indicator(now).filter(|_| !active_dragged) {
            self.draw_active_tab(g, r, radius);
        }
        let drag_index = drag.map(|(i, _, _)| i);
        let mut dragged_instances = None;
        for i in (0..self.chrome.tabs.len()).filter(|&i| Some(i) != drag_index).chain(drag_index) {
            let slot = self.chrome.tabs[i].clone();
            let key = self.tabs[i].key;
            let Some(r) = self.tab_strip.rect(key, now) else { continue };
            let label = self.tab_strip.recycle_label(key);
            let paint = self.tab_ghost(i, label);
            if r.w <= 0.0 || r.h <= 0.0 {
                self.tab_strip.remember(key, paint);
                continue;
            }
            let r = match self.drag {
                Drag::Tab { index, grab, moved: true, .. } if index == i => crate::tab_motion::TabStrip::drag_rect(r, (mx, my), grab, lift),
                _ => r,
            };
            g.dl.set_clip(Some(r));
            let active = i == self.active;
            let hovered = slot.rect.contains(mx, my);
            let dragging = drag_index == Some(i);
            let tab_alpha = self.hover_state.tabs.alpha(TabHover::Tab(key), now) + self.hover_state.tabs.alpha(TabHover::Close(key), now);
            if dragging {
                dragged_instances = Some(g.dl.instances.len());
                if lift > 0.0 {
                    g.dl.set_clip(None);
                    g.dl.shadow(Rect::new(r.x, r.y + 3.0 * s, r.w, r.h), theme.shadow, radius, 10.0 * s);
                    g.dl.set_clip(Some(r));
                    g.dl.round_rect(r, theme.tab_active, radius);
                    g.dl.outline(r, theme.overlay_border, radius, s.max(1.0));
                } else {
                    self.draw_active_tab(g, r, radius);
                }
            } else if !active {
                if let Some(fill) = opacity(theme.tab_hover, tab_alpha) {
                    g.dl.round_rect(Rect::new(r.x + 2.0 * s, r.y + 2.0 * s, r.w - 4.0 * s, r.h - 6.0 * s), fill, (6.0 * s).round());
                }
                if !self.chrome.vertical && i + 1 != self.active && i + 1 < self.chrome.tabs.len() {
                    if let Some(fill) = opacity(theme.divider, 1.0 - tab_alpha) {
                        let lh = (16.0 * s).round();
                        g.dl.rect(Rect::new(r.right() - 1.0, r.y + ((r.h - lh) / 2.0).round(), (1.0 * s).max(1.0), lh), fill);
                    }
                }
            }
            self.draw_tab_mark(g, r, paint.color);
            let show_close = slot.close.w > 0.0 && (active || hovered);
            let close = Rect::new(slot.close.x + r.right() - slot.rect.right(), slot.close.y + r.y - slot.rect.y, slot.close.w, slot.close.h);
            let text_x = r.x + (12.0 * s).round();
            let text_end = if show_close { close.x - 4.0 * s } else { r.right() - 12.0 * s };
            let y = baseline(g, r, ui);
            let checking = matches!(self.tabs[i].command_watch, crate::close::CommandWatch::Polling { .. });
            let watched = self.tabs[i].output_watch.is_some();
            let frame = if active { indicators } else { self.tab_frame(i) };
            let state = frame.state;
            let locked = self.tabs[i].root.any_pane(|id| self.is_read_only(id));
            let lock = FontStyle::new(FontFamily::Icons, (13.0 * s).round(), false);
            match self.rename.as_ref().filter(|n| n.tab == i) {
                Some(edit) => {
                    let field = Rect::new(text_x - (5.0 * s).round(), r.y + (5.0 * s).round(), (text_end - text_x + 8.0 * s).max(0.0).round(), r.h - (10.0 * s).round());
                    g.dl.round_rect(field, theme.surface, (4.0 * s).round());
                    g.dl.outline(field, theme.accent, (4.0 * s).round(), (1.0 * s).round().max(1.0));
                    let w = self.field_text(g, Some(Field::Tab(i)), Rect::new(text_x, field.y, (text_end - text_x).max(0.0), field.h), &edit.text, y, ui);
                    let caret_h = (14.0 * s).round();
                    g.dl.rect(Rect::new(text_x + w + 1.0, field.y + ((field.h - caret_h) / 2.0).round(), (1.0 * s).round().max(1.0), caret_h), theme.accent);
                }
                None if paint.pinned && locked => centered(g, r, "\u{E72E}", lock, theme.accent),
                None if paint.pinned && state.is_some() => draw_program_state(&mut g.dl, &mut self.busy, state.unwrap(), r, s, theme.accent),
                None if paint.pinned && checking => draw_busy_spinner(&mut g.dl, &mut self.busy, r, s, theme.accent),
                None if paint.pinned && watched => draw_waiting_ring(&mut g.dl, r, s, theme.accent),
                None if paint.pinned => self.draw_pinned_tab(g, r, ui, &paint, active, if frame.needs_input { Some(Color::rgb(0xe0823d)) } else { frame.activity.then_some(theme.accent) }),
                None => {
                    let mut x = text_x;
                    if locked && text_end - x >= 14.0 * s {
                        centered(g, Rect::new(x, r.y, 14.0*s, r.h), "\u{E72E}", lock, theme.accent);
                        x += (19.0*s).round();
                    }
                    if let Some(state) = state.filter(|_| text_end - x >= 16.0 * s) {
                        draw_program_state(&mut g.dl, &mut self.busy, state, Rect::new(x, r.y, 14.0*s, r.h), s, theme.accent);
                        x += (20.0*s).round();
                    } else if (checking || watched) && text_end - x >= 16.0 * s {
                        let area = Rect::new(x, r.y, 14.0 * s, r.h);
                        if checking {
                            draw_busy_spinner(&mut g.dl, &mut self.busy, area, s, theme.accent);
                        } else {
                            draw_waiting_ring(&mut g.dl, area, s, theme.accent);
                        }
                        x += (20.0 * s).round();
                    }
                    let needs_input = frame.needs_input;
                    if (frame.activity || needs_input) && state != Some(ProgramState::Waiting) {
                        let d = (6.0 * s).round();
                        g.dl.circle(Rect::new(x, r.y + ((r.h - d) / 2.0).round(), d, d), if needs_input { Color::rgb(0xe0823d) } else { theme.accent });
                        x += d + (6.0 * s).round();
                    }
                    if let Some((label, tint)) = &paint.badge {
                        let style = tab_badge_style(s);
                        let w = (g.measure(label, style) + 6.0 * s).round();
                        let gap = (10.0 * s).round();
                        if x + w + gap + 13.0 * s <= text_end {
                            let badge = Rect::new(x, r.y + ((r.h - 16.0 * s) / 2.0).round(), w, (16.0 * s).round());
                            draw_tab_badge(g, badge, label, *tint, s);
                            x = badge.right() + gap;
                        }
                    }
                    let room = (text_end - x).max(0.0);
                    let suffix = self.panes.get(&self.tabs[i].focus).and_then(|p| p.status.program.as_deref());
                    let suffix_w = suffix.map_or(0.0, |name| (g.measure(name, ui) + 8.0 * s).min(room * 0.44));
                    let used = g.text(x, y, &paint.label, ui, if active { theme.text } else { theme.text_dim }, (room - suffix_w).max(0.0));
                    if let Some(name) = suffix { g.text(x + used + 6.0 * s, y, name, ui, theme.text_dim, (room - used - 6.0 * s).max(0.0)); }
                }
            }
            if let Some(progress) = frame.progress {
                use aster_vt::ProgressState;
                let track = Rect::new(r.x + (10.0 * s).round(), r.bottom() - (4.0 * s).round(), r.w - (20.0 * s).round(), (2.0 * s).round().max(1.0));
                let (fraction, ink) = match progress.state {
                    ProgressState::Normal => (f32::from(progress.percent) / 100.0, theme.accent),
                    ProgressState::Error => (1.0, theme.close_hover),
                    ProgressState::Paused => (f32::from(progress.percent) / 100.0, theme.text_dim),
                    ProgressState::Indeterminate => (1.0, theme.accent.alpha(0x80)),
                };
                let fraction = self.busy.progress(ProgressBar::Tab(self.tabs[i].key), fraction);
                g.dl.rect(track, theme.divider);
                g.dl.rect(Rect::new(track.x, track.y, (track.w * fraction).round(), track.h), ink);
            }
            let close_fill = hover_fill(&self.hover_state.tabs, TabHover::Close(key), now, theme.button_hover);
            if let Some(fill) = close_fill {
                g.dl.round_rect(close, fill, (4.0 * s).round());
            }
            if show_close || close_fill.is_some() {
                centered(g, close, G_CLOSE, FontStyle::new(FontFamily::Icons, (8.0 * s).round(), false), if active { theme.text } else { theme.text_dim });
            }
            self.tab_strip.remember(key, paint);
        }
        if lift > 0.0 {
            if let Some(start) = dragged_instances.take() {
                g.dl.fade(start, 1.0 - 0.14 * lift);
                self.tab_strip.floating.extend(g.dl.instances.drain(start..));
            }
        }
        g.dl.confine(strip_start, bar);
        let tabs_end = g.dl.instances.len();
        let c = &self.chrome;
        g.dl.set_clip(Some(c.tab_bar));
        let (plus, menu) = self.tab_strip.buttons(now);
        if let Some(fill) = hover_fill(&self.hover_state.tabs, TabHover::Plus, now, theme.button_hover) {
            g.dl.round_rect(plus, fill, (6.0 * s).round());
        }
        centered(g, plus, G_PLUS, icons, theme.text_dim);
        if c.more.w > 0.0 {
            let fill = if self.drag == Drag::MoreTabs && hot == Some(TabHover::More) { Some(theme.button_press) }
                else { hover_fill(&self.hover_state.tabs, TabHover::More, now, theme.button_hover) };
            if let Some(fill) = fill {
                g.dl.round_rect(c.more, fill, (6.0 * s).round());
            }
            centered(g, c.more, &format!("+{}", c.hidden), ui, theme.text_dim);
        }
        if let Some(color) = self.workspace_info.color.filter(|_| !self.workspaces.is_empty()) {
            let d = (6.0 * s).round();
            g.dl.circle(Rect::new(plus.right() - d - 2.0 * s, plus.y + 2.0 * s, d, d), Color::rgb(color));
        }
        if menu.w > 0.0 && menu.h > 0.0 {
            let fill = if self.drag == Drag::TabProfiles && hot == Some(TabHover::Menu) { Some(theme.button_press) }
                else { hover_fill(&self.hover_state.tabs, TabHover::Menu, now, theme.button_hover) };
            if let Some(fill) = fill {
                g.dl.round_rect(menu, fill, (6.0 * s).round());
            }
            g.dl.chevron((menu.x + menu.w / 2.0, menu.y + menu.h / 2.0), 8.0 * s, 90.0, 1.5 * s, theme.text_dim);
        }
        if let Some(start) = dragged_instances {
            g.dl.instances[start..].rotate_left(tabs_end - start);
        }
        if c.settings.w > 0.0 && c.settings.h > 0.0 {
            let pressed = self.drag == Drag::SettingsButton && hot == Some(TabHover::Settings);
            let fill = if pressed { Some(theme.button_press) }
                else { hover_fill(&self.hover_state.tabs, TabHover::Settings, now, theme.button_hover) };
            if let Some(fill) = fill {
                g.dl.round_rect(c.settings, fill, (6.0 * s).round());
            }
            let gear = FontStyle::new(FontFamily::Icons, (16.0 * s).round(), false);
            centered(g, c.settings, G_SETTINGS, gear, theme.text);
        }
        if c.caption.h <= 0.0 { g.dl.set_clip(None); return; }
        g.dl.set_clip(Some(c.caption));
        for (r, glyph, area) in [(c.min, G_MIN, HitArea::Minimize), (c.max, if maximized { G_RESTORE } else { G_MAX }, HitArea::Maximize), (c.close, G_CLOSE, HitArea::Close)] {
            let pressed = self.drag == Drag::Button(area);
            let close = area == HitArea::Close;
            let hot_ink = if close { theme.close_hover } else { theme.button_hover };
            let fill = if pressed { Some(if close { theme.close_hover } else { theme.button_press }) }
                else { hover_fill(&self.hover_state.window, area, now, hot_ink) };
            if let Some(fill) = fill {
                g.dl.rect(r, fill);
            }
            let ink = if close && (window_hot == Some(area) || pressed) { Color::rgb(0xFFFFFF) } else { theme.text };
            centered(g, r, glyph, icons, ink);
        }
        g.dl.set_clip(None);
    }

    fn draw_active_tab<B: TextBackend>(&self, g: &mut Gfx<B>, r: Rect, radius: f32) {
        g.dl.set_clip(Some(r));
        let shape = match self.config.appearance.tab_bar_position {
            crate::config::TabBarPosition::Top => Rect::new(r.x, r.y, r.w, r.h + radius),
            crate::config::TabBarPosition::Bottom => Rect::new(r.x, r.y - radius, r.w, r.h + radius),
            _ => r.inset(0.0, (2.0 * self.ui()).round()),
        };
        g.dl.round_rect(shape, self.theme.tab_active, radius);
    }

    fn draw_tab_mark<B: TextBackend>(&self, g: &mut Gfx<B>, r: Rect, color: Option<Color>) {
        let s = self.ui();
        let inset = (10.0 * s).round();
        if let Some(ink) = color.filter(|_| r.w > 2.0 * inset) {
            g.dl.round_rect(Rect::new(r.x + inset, r.y + (3.0 * s).round(), r.w - 2.0 * inset, (3.0 * s).round().max(2.0)), ink, (1.5 * s).round());
        }
    }

    fn tab_ghost(&self, index: usize, mut label: String) -> TabGhost {
        let pinned = self.tabs[index].pinned;
        let badge = self.tab_badge(index);
        self.write_tab_label(index, &mut label);
        if pinned && badge.is_none() && label.is_empty() {
            self.write_tab_title(&self.tabs[index], &mut label);
        }
        TabGhost { label, color: self.tab_color(index), badge, pinned }
    }

    fn draw_pinned_tab<B: TextBackend>(&self, g: &mut Gfx<B>, r: Rect, ui: FontStyle, tab: &TabGhost, active: bool, activity: Option<Color>) {
        let s = self.ui();
        let number = &tab.label;
        let ink = if active { self.theme.text } else { self.theme.text_dim };
        let mut dot = (r.right() - 8.0 * s, r.y + 7.0 * s);
        if let Some((label, tint)) = &tab.badge {
            let number_w = g.measure(number, ui);
            let gap = if number.is_empty() { 0.0 } else { (3.0 * s).round() };
            let badge_w = (g.measure(label, tab_badge_style(s)) + 6.0 * s).round().min((r.w - number_w - gap).max(0.0));
            let x = (r.x + (r.w - number_w - gap - badge_w) / 2.0).round();
            let badge = Rect::new(x + number_w + gap, r.y + ((r.h - 16.0 * s) / 2.0).round(), badge_w, (16.0 * s).round());
            let y = baseline(g, r, ui);
            g.text(x, y, number, ui, ink, number_w + 1.0);
            draw_tab_badge(g, badge, label, *tint, s);
            dot = (badge.right(), badge.y);
        } else {
            let y = baseline(g, r, ui);
            let width = (r.w - 8.0 * s).max(0.0);
            let w = g.measure(number, ui).min(width);
            g.text((r.x + (r.w - w) / 2.0).round(), y, number, ui, ink, width);
        }
        if let Some(color) = activity {
            let diameter = (6.0 * s).round();
            g.dl.circle(Rect::new(dot.0 - diameter / 2.0, dot.1 - diameter / 2.0, diameter, diameter), color);
        }
    }

    fn tab_badge(&self, index: usize) -> Option<(std::borrow::Cow<'static, str>, u32)> {
        if !self.config.appearance.tab_icon {
            return None;
        }
        self.panes.get(&self.tabs[index].focus).map(|pane| crate::picker::badge(&pane.profile))
    }

    fn draw_profile_group_mark<B: TextBackend>(&self, g: &mut Gfx<B>, rect: Rect, x: f32, group: &crate::profile::ProfileGroup, font: FontStyle) -> f32 {
        let s = self.ui();
        let tint = group.color.as_deref().and_then(aster_vt::schemes::parse_hex).map(color);
        if let Some(icon) = group.icon.as_deref().filter(|v| !v.is_empty()) {
            let y = baseline(g, rect, font);
            x + g.text(x, y, icon, font, tint.unwrap_or(self.theme.text_dim), 32.0 * s) + 7.0 * s
        } else if let Some(ink) = tint {
            g.dl.circle(Rect::new(x, rect.y + (rect.h - 9.0 * s) * 0.5, 9.0 * s, 9.0 * s), ink);
            x + 16.0 * s
        } else {
            x
        }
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

    fn draw_table_chip<B: TextBackend>(&self, g: &mut Gfx<B>, area: Rect) {
        let Some(table) = &self.key_table else { return };
        let s = self.ui();
        if area.w < 18.0 * s || area.h < 10.0 * s { return; }
        let h = (19.0 * s).min(area.h);
        let chip = Rect::new(area.x + 2.0 * s, area.y + (area.h - h) / 2.0, area.w - 4.0 * s, h);
        g.dl.round_rect(chip, self.theme.surface, 4.0 * s);
        g.dl.outline(chip, self.theme.accent, 4.0 * s, s.round().max(1.0));
        let style = FontStyle::new(FontFamily::Ui, 11.5 * s, false);
        let width = (chip.w - 8.0 * s).max(0.0);
        let x = chip.x + ((chip.w - g.measure(&table.name, style).min(width)) / 2.0).round();
        let y = baseline(g, chip, style);
        g.text(x, y, &table.name, style, self.theme.text, width);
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

    fn draw_search_ruler<B: TextBackend>(&self, g: &mut Gfx<B>, pane: PaneId) {
        let Some(track) = self.search_ruler_rect() else { return };
        if self.search.as_ref().is_none_or(|bar| bar.pane != pane) { return; }
        let Some(overview) = &self.pane_search.ruler else { return };
        if overview.index.rows.is_empty() { return; }
        let theme = self.theme;
        g.dl.rect(track, theme.overlay.alpha(0xA0));
        let viewport = crate::search::ruler_viewport(track, overview.viewport_start, overview.viewport_rows, overview.total_lines);
        g.dl.rect(viewport, theme.text_dim.alpha(0x72));
        for mark in &self.pane_search.projection.marks {
            let color = if mark.current { rgb(theme.search_current) } else { rgb(theme.search_match).alpha(0xC0) };
            g.dl.rect(mark.rect, color);
        }
    }

    fn draw_sliding_search<B: TextBackend>(&mut self, g: &mut Gfx<B>, now: Instant) {
        let open = self.search_geometry().filter(|geo| geo.frame.h > 0.0);
        let snapshot = open.as_ref().map(|geo| (geo.frame.h, None));
        let animate = self.animations();
        let height = self.panel_motion.search.update(snapshot, animate, now, &mut self.motion);
        let Some((full, snapshot)) = self.panel_motion.search.content.as_ref() else { return };
        let Some(bar) = self.search.as_ref().filter(|_| open.is_some()).or(snapshot.as_ref()) else { return };
        let Some((_, pane)) = self.layout.panes.iter().find(|(id, _)| *id == bar.pane) else { return };
        let geo = crate::search::geometry(*pane, self.ui());
        let from = self.draw_search(g, &geo, bar, open.is_some());
        if height <= 0.0 {
            g.dl.instances.truncate(from);
        } else if height < *full {
            g.dl.shift(from, 0.0, height - full);
            g.dl.confine(from, Rect::new(pane.x, geo.frame.y, pane.w, height + (14.0 * self.ui()).round()));
        }
    }

    fn draw_search<B: TextBackend>(&self, g: &mut Gfx<B>, geo: &crate::search::SearchGeometry, bar: &crate::search::SearchBar, open: bool) -> usize {
        use crate::search::SearchHit;
        if open {
            self.draw_search_ruler(g, bar.pane);
        }
        let from = g.dl.instances.len();
        let s = self.ui();
        let theme = self.theme;
        let radius = (6.0 * s).round();
        g.dl.shadow(Rect::new(geo.frame.x, geo.frame.y + 3.0 * s, geo.frame.w, geo.frame.h), theme.shadow, radius, (10.0 * s).round());
        g.dl.round_rect(geo.frame, theme.overlay, radius);
        let border = if bar.error || bar.missing { Color::rgb(0xD9534F) } else { theme.overlay_border };
        g.dl.outline(geo.frame, border, radius, (1.0 * s).round().max(1.0));
        let ui = FontStyle::new(FontFamily::Ui, (12.5 * s).round(), false);
        let y = baseline(g, geo.field, ui);
        if bar.query.is_empty() && self.preedit.is_empty() {
            g.text(geo.field.x, y, t("Search"), ui, theme.text_dim, geo.field.w);
        }
        let small = FontStyle::new(FontFamily::Ui, (11.5 * s).round(), false);
        let counter = (!bar.query.is_empty()).then(|| match bar.current {
            _ if bar.error => if g.measure(t("Error"), small) <= geo.field.w * 0.5 { t("Error").into() } else { "!".into() },
            _ if bar.pending => "…".into(),
            Some(c) => format!("{c}/{}", bar.count),
            None => format!("{}", bar.count),
        });
        let cw = counter.as_ref().map_or(0.0, |c| g.measure(c, small));
        if let Some(c) = &counter {
            let cy = baseline(g, geo.field, small);
            g.text(geo.field.right() - cw, cy, c, small, if bar.missing || bar.error { Color::rgb(0xD9534F) } else { theme.text_dim }, cw + 1.0);
        }
        let w = self.field_text(g, open.then_some(Field::Search(bar.pane)), Rect::new(geo.field.x, geo.field.y, (geo.field.w - cw - 8.0 * s).max(0.0), geo.field.h), &bar.query, y, ui);
        let caret_h = (16.0 * s).round();
        g.dl.rect(Rect::new(geo.field.x + w + 1.0, geo.field.y + ((geo.field.h - caret_h) / 2.0).round(), (1.0 * s).round().max(1.0), caret_h), theme.accent);
        let options = self.config.terminal.search_options;
        let icons = FontStyle::new(FontFamily::Icons, (10.0 * s).round(), false);
        let (mx, my) = self.layer_mouse(Owner::Base);
        for (hit, r) in geo.buttons {
            let on = match hit {
                SearchHit::Case => options.case_sensitive,
                SearchHit::Regex => options.regex,
                SearchHit::Word => options.whole_word,
                SearchHit::Command => bar.command.is_some(),
                _ => false,
            };
            if on {
                g.dl.round_rect(r, theme.accent.alpha(0x50), (4.0 * s).round());
            } else if open && r.contains(mx, my) {
                g.dl.round_rect(r, theme.button_hover, (4.0 * s).round());
            }
            let ink = if on { theme.text } else { theme.text_dim };
            match hit {
                SearchHit::Case => centered(g, r, "Aa", ui, ink),
                SearchHit::Regex => centered(g, r, ".*", ui, ink),
                SearchHit::Command => centered(g, r, t("In selected command"), small, ink),
                SearchHit::Word => centered(g, r, "W", ui, ink),
                SearchHit::Older => centered(g, r, "\u{E70E}", icons, ink),
                SearchHit::Newer => centered(g, r, "\u{E70D}", icons, ink),
                SearchHit::Close => centered(g, r, G_CLOSE, FontStyle::new(FontFamily::Icons, (8.0 * s).round(), false), ink),
                SearchHit::Field => {}
            }
        }
        from
    }

    fn draw_search_fault<B: TextBackend>(&self, g: &mut Gfx<B>) {
        let (x, y) = self.layer_mouse(Owner::Base);
        if !self.search_fault_at(x, y) { return; }
        let Some(geo) = self.search_geometry() else { return };
        let s = self.ui();
        let style = FontStyle::new(FontFamily::Ui, 12.0 * s, false);
        let pad = 7.0 * s;
        let lines = wrapped_info(g, t("Invalid regular expression"), style, (geo.frame.w - 2.0 * pad).max(1.0));
        let width = lines.iter().map(|line| g.measure(line, style)).fold(0.0, f32::max) + 2.0 * pad;
        let row = 24.0 * s;
        let tip = Rect::new(geo.frame.x.round(), (geo.frame.bottom() + 4.0 * s).round(), width.ceil(), row * lines.len() as f32);
        g.dl.round_rect(tip, self.theme.overlay, 4.0 * s);
        g.dl.outline(tip, self.theme.overlay_border, 4.0 * s, s);
        for (index, line) in lines.iter().enumerate() {
            let base = baseline(g, Rect::new(tip.x, tip.y + row * index as f32, tip.w, row), style);
            g.text(tip.x + pad, base, line, style, self.theme.text, tip.w - 2.0 * pad);
        }
    }

    fn draw_popup_hint<B: TextBackend>(&mut self, g: &mut Gfx<B>, pane: Rect, layer: Layer, text: Option<&str>) {
        let from = self.layers.start(&mut g.dl, layer, self.layers.opened(layer, text.is_some()), POP);
        if let Some(text) = text {
            let frame = self.draw_hint(g, pane, text, false);
            self.layers.pop(&mut g.dl, layer, from, frame, 0, POP);
        }
    }

    fn draw_resize_overlay<B: TextBackend>(&self, g: &mut Gfx<B>, pane: Rect, size: Size) {
        let s = self.ui();
        let label = tf("{cols} × {rows}", &[("cols", &size.cols.to_string()), ("rows", &size.rows.to_string())]);
        let ui = FontStyle::new(FontFamily::Ui, (14.0*s).round(), true);
        let w = (g.measure(&label, ui) + 28.0*s).round();
        let h = (34.0*s).round();
        if w > pane.w || h > pane.h { return; }
        let area = Rect::new(pane.x + (pane.w - w)*0.5, pane.y + (pane.h - h)*0.5, w, h).snap();
        g.dl.round_rect(area, self.theme.overlay, 8.0*s);
        g.dl.outline(area, self.theme.overlay_border, 8.0*s, s.max(1.0));
        centered(g, area, &label, ui, self.theme.text);
    }

    fn draw_hint<B: TextBackend>(&self, g: &mut Gfx<B>, pane: Rect, text: &str, busy: bool) -> Rect {
        let s = self.ui();
        let theme = self.theme;
        let h = hint_height(s);
        let r = Rect::new(pane.x, pane.bottom() - h, pane.w, h);
        g.dl.rect(r, theme.overlay);
        g.dl.rect(Rect::new(r.x, r.y, r.w, (1.0 * s).round().max(1.0)), theme.accent);
        let ui = FontStyle::new(FontFamily::Ui, (12.5 * s).round(), false);
        let mut inner = r.inset((14.0 * s).round(), 0.0);
        if busy {
            let pad = (20.0 * s).round();
            inner.x += pad;
            inner.w = (inner.w - pad).max(0.0);
        }
        let y = baseline(g, inner, ui);
        g.text(inner.x, y, text, ui, theme.text, inner.w);
        r
    }

    fn draw_offer<B: TextBackend>(&self, g: &mut Gfx<B>, pane: Rect, state: crate::app::PaneTransfer, typed: &str, busy: bool) -> Rect {
        use crate::app::PaneTransfer;
        match state {
            PaneTransfer::Incoming => return self.draw_hint(g, pane, t("The remote side wants to send files. Enter receives them into Downloads, Esc refuses."), false),
            PaneTransfer::Running => return self.draw_hint(g, pane, t("Transfer in progress. Esc cancels."), busy),
            PaneTransfer::AwaitingFiles | PaneTransfer::DebugPath { .. } | PaneTransfer::None => {}
        }
        let s = self.ui();
        let theme = self.theme;
        let h = (64.0 * s).round();
        let r = Rect::new(pane.x, pane.bottom() - h, pane.w, h);
        g.dl.rect(r, theme.overlay);
        g.dl.rect(Rect::new(r.x, r.y, r.w, (1.0 * s).round().max(1.0)), theme.accent);
        let ui = FontStyle::new(FontFamily::Ui, (12.5 * s).round(), false);
        let pad = (14.0 * s).round();
        let first = Rect::new(r.x + pad, r.y + (6.0 * s).round(), r.w - 2.0 * pad, (24.0 * s).round());
        let y = baseline(g, first, ui);
        let label = if matches!(state, PaneTransfer::DebugPath { .. }) { t("Type a file path and press Enter. Esc cancels.") } else { t("Send files: drop them here, or type a path and press Enter. Esc cancels.") };
        g.text(first.x, y, label, ui, theme.text_dim, first.w);
        let field = Rect::new(r.x + pad, first.bottom() + (2.0 * s).round(), r.w - 2.0 * pad, (26.0 * s).round());
        g.dl.round_rect(field, theme.surface, (4.0 * s).round());
        g.dl.outline(field, theme.accent, (4.0 * s).round(), (1.0 * s).round().max(1.0));
        let inner = field.inset((8.0 * s).round(), 0.0);
        let fy = baseline(g, inner, ui);
        let w = g.text(inner.x, fy, typed, ui, theme.text, inner.w);
        let caret_h = (14.0 * s).round();
        g.dl.rect(Rect::new(inner.x + w + 1.0, field.y + ((field.h - caret_h) / 2.0).round(), (1.0 * s).round().max(1.0), caret_h), theme.accent);
        r
    }

    fn draw_paste_editor<B: TextBackend>(&mut self, g: &mut Gfx<B>) {
        let s = self.ui();
        let layer = Layer::PasteEditor;
        let from = self.layers.start(&mut g.dl, layer, self.layers.opened(layer, self.paste_editor.is_some()), POP);
        let Some(editor) = self.paste_editor.as_mut() else { return };
        editor.cell_width = g.measure("M", FontStyle::new(FontFamily::Mono, (13.0 * s).round(), false)).max(s);
        let geo = editor.layout(self.chrome.content, s);
        let editor = self.paste_editor.as_ref().unwrap();
        let theme = self.theme;
        let ui = FontStyle::new(FontFamily::Ui, (12.0 * s).round(), false);
        g.dl.rect(self.chrome.content, theme.shadow.alpha(0x40));
        g.dl.round_rect(geo.frame, theme.overlay, 8.0 * s);
        g.dl.outline(geo.frame, theme.overlay_border, 8.0 * s, s.max(1.0));
        self.draw_editor_text(g, geo.view, &editor.editor, editor.document.as_ref().map(|d| d.title()).unwrap_or_else(|| t("Paste special…")), editor.focus == 0, None);
        g.dl.set_clip(Some(geo.frame));
        for (i, &rect) in geo.controls.iter().enumerate() {
            if rect.w <= 0.0 { continue; }
            let focus = editor.focus == i + 1;
            if matches!(i, 5 | 6) {
                let label = if i == 5 { t("Characters per chunk") } else { t("Delay (ms)") };
                self.draw_editor_field(g, rect, (label, &editor.numbers[i - 5]), ProfileFieldControl::Text, focus, None);
                continue;
            }
            let label = if i < 5 { crate::paste_editor::Transform::ALL[i].label() } else if i == 7 && editor.document.is_some() { t("Save") } else if i == 7 { t("Paste") } else { t("Cancel") };
            let hover = rect.contains(self.layer_mouse(Owner::PasteEditor).0, self.layer_mouse(Owner::PasteEditor).1);
            g.dl.round_rect(rect, if i == 7 { theme.accent } else if hover { theme.button_hover } else { theme.tab_active }, 5.0 * s);
            g.dl.outline(rect, if focus { theme.text } else { theme.overlay_border }, 5.0 * s, s.max(1.0));
            centered(g, rect, label, ui, if i == 7 { theme.on_accent } else { theme.text });
        }
        g.dl.set_clip(None);
        self.layers.pop(&mut g.dl, layer, from, geo.frame, 1, POP);
    }

    fn draw_paste<B: TextBackend>(&mut self, g: &mut Gfx<B>, m: Metrics) {
        let layer = Layer::Paste;
        let from = self.layers.start(&mut g.dl, layer, self.paste_confirm.as_ref().map(|confirm| confirm.opened_at), POP);
        let Some(geo) = self.paste_geometry() else { return };
        let Some(confirm) = self.paste_confirm.as_ref() else { return };
        let s = self.ui();
        let theme = self.theme;
        let radius = (8.0 * s).round();
        let line = (1.0 * s).round().max(1.0);
        g.dl.rect(self.chrome.content, theme.shadow.alpha(0x40));
        g.dl.shadow(Rect::new(geo.frame.x, geo.frame.y + 6.0 * s, geo.frame.w, geo.frame.h), theme.shadow, radius, (18.0 * s).round());
        g.dl.round_rect(geo.frame, theme.overlay, radius);
        g.dl.outline(geo.frame, theme.overlay_border, radius, line);
        let title = FontStyle::new(FontFamily::Ui, (14.0 * s).round(), true);
        let ui = FontStyle::new(FontFamily::Ui, (12.5 * s).round(), false);
        let ty = baseline(g, geo.title, title);
        g.text(geo.title.x, ty, &confirm.title(), title, theme.text, geo.title.w);
        if let Some(details) = geo.details {
            let y = baseline(g, details, ui);
            g.text(details.x, y, &confirm.size_details(), ui, theme.text_dim, details.w);
        }
        if geo.preview.h > 0.0 {
            g.dl.round_rect(geo.preview, theme.surface, (5.0 * s).round());
            g.dl.outline(geo.preview, theme.overlay_border, (5.0 * s).round(), line);
        }
        let mono = FontStyle::new(FontFamily::Mono, m.px, false);
        let inner = geo.preview.inset((10.0 * s).round(), (8.0 * s).round());
        for (k, text) in confirm.lines().take(geo.lines).enumerate() {
            let y = inner.y + k as f32 * m.h + m.baseline;
            g.text(inner.x, y.round(), &text.replace('\t', "    "), mono, theme.text, inner.w);
        }
        if geo.remaining > 0 {
            let y = inner.y + geo.lines as f32 * m.h + m.baseline;
            let ui = FontStyle::new(FontFamily::Ui, (12.0 * s).round(), false);
            g.text(inner.x, y.round(), &tf("and {count} more", &[("count", &geo.remaining.to_string())]), ui, theme.text_dim, inner.w);
        }
        let (mx, my) = self.layer_mouse(Owner::Paste);
        for (i, (r, button)) in geo.buttons.iter().zip(confirm.buttons).enumerate() {
            let chosen = confirm.button == i;
            if chosen {
                g.dl.round_rect(*r, theme.accent, (5.0 * s).round());
            } else {
                g.dl.round_rect(*r, if r.contains(mx, my) { theme.button_hover } else { theme.tab_active }, (5.0 * s).round());
                g.dl.outline(*r, theme.overlay_border, (5.0 * s).round(), line);
            }
            centered(g, *r, button.label(), ui, if chosen { theme.on_accent } else { theme.text });
        }
        self.layers.pop(&mut g.dl, layer, from, geo.frame, 1, POP);
    }

    fn draw_ssh_toolbar<B: TextBackend>(&self, g: &mut Gfx<B>, pane: PaneId, toolbar: &crate::ssh_toolbar::Toolbar, open: bool) {
        let s = self.ui();
        let theme = self.theme;
        let ui = FontStyle::new(FontFamily::Ui, (12.0 * s).round(), false);
        let line = s.round().max(1.0);
        let (mx, my) = self.layer_mouse(Owner::Base);
        let names = [if toolbar.buttons[0].w >= g.measure(t("Reconnect"), ui) + 10.0 * s { t("Reconnect") } else { "↻" }, t("SFTP"), t("Ports")];
        for ((button, label), enabled) in toolbar.buttons.iter().zip(names).zip(self.ssh_toolbar_buttons(pane)) {
            let active = open && enabled && button.contains(mx, my);
            g.dl.round_rect(*button, if active { theme.button_hover } else { theme.surface }, 4.0 * s);
            g.dl.outline(*button, if active { theme.accent } else { theme.overlay_border }, 4.0 * s, line);
            centered(g, *button, label, ui, if enabled { theme.text } else { theme.text_dim });
        }
        if let (Some(chip), Some(status)) = (toolbar.status, self.pane_ssh_status(pane)) {
            use crate::ssh_status::Tone;
            let now = self.clock();
            let palette = self.pane_palette(pane);
            let color = match status.tone() {
                Tone::Good => crate::theme::color(palette.ansi[2]),
                Tone::Busy => crate::theme::color(palette.ansi[3]),
                Tone::Bad => crate::theme::color(palette.ansi[1]),
            };
            let hovered = open && chip.contains(mx, my);
            if hovered && status.can_reconnect() {
                g.dl.round_rect(chip, theme.button_hover, 4.0 * s);
            }
            let dot = (7.0 * s).round();
            g.dl.circle(Rect::new(chip.x + 6.0 * s, chip.y + (chip.h - dot) / 2.0, dot, dot), color);
            let tx = chip.x + 6.0 * s + dot + 6.0 * s;
            let y = baseline(g, chip, ui);
            let width = (chip.right() - tx - 6.0 * s).max(0.0);
            let mut label = self.ssh_label(pane, status, now);
            if g.measure(&label, ui) > width {
                let dots = g.measure("…", ui);
                if dots > width { return; }
                let mut end = g.hit(&label, ui, width - dots);
                loop {
                    label.truncate(end);
                    label.push('…');
                    if end == 0 || g.measure(&label, ui) <= width { break; }
                    end = label[..end].char_indices().next_back().map_or(0, |(at, _)| at);
                }
            }
            g.text(tx, y, &label, ui, theme.text_dim, width);
        }
    }

    fn draw_ssh_status_tip<B: TextBackend>(&self, g: &mut Gfx<B>, area: Rect, now: Instant) {
        let (x, y) = self.layer_mouse(Owner::Base);
        let Some((id, rect)) = self.pane_at(x, y) else { return };
        let Some(chip) = self.ssh_toolbar(id, rect).and_then(|bar| bar.status).filter(|r| r.contains(x, y)) else { return };
        let Some(status) = self.pane_ssh_status(id) else { return };
        let s = self.ui();
        let style = FontStyle::new(FontFamily::Ui, (12.0 * s).round(), false);
        let pad = 8.0 * s;
        let width = (area.w - 2.0 * pad).min(480.0 * s);
        if width <= 0.0 { return; }
        let mut text = self.ssh_label(id, status, now);
        if let Some(details) = status.details(now) { text.push('\n'); text.push_str(&details); }
        let rows = wrapped_info(g, &text, style, width);
        let row = 18.0 * s;
        let w = (rows.iter().map(|line| g.measure(line, style)).fold(0.0, f32::max).ceil() + 2.0 * pad).min(area.w);
        let h = (row * rows.len() as f32 + pad).min(area.h);
        let top = if chip.bottom() + 4.0 * s + h <= area.bottom() { chip.bottom() + 4.0 * s } else { (chip.y - h - 4.0 * s).max(area.y) };
        let tip = Rect::new(chip.x.min(area.right() - w).max(area.x), top, w, h).snap();
        g.dl.round_rect(tip, self.theme.overlay, 4.0 * s);
        g.dl.outline(tip, self.theme.overlay_border, 4.0 * s, s.round().max(1.0));
        for (i, label) in rows.iter().enumerate() {
            let r = Rect::new(tip.x + pad, tip.y + pad / 2.0 + i as f32 * row, (tip.w - 2.0 * pad).max(0.0), row);
            if r.bottom() > tip.bottom() { break; }
            let y = baseline(g, r, style);
            g.text(r.x, y, label, style, self.theme.text, r.w);
        }
    }

    fn draw_ssh_forward_form<B: TextBackend>(&self, g: &mut Gfx<B>, area: Rect, form: &crate::ssh_forward_form::ForwardForm) -> Rect {
        use crate::ssh_forward_form::{ADD, CANCEL, SAVE};
        let geo = form.geometry(area, self.ui());
        let s = geo.scale;
        let theme = self.theme;
        let ui = FontStyle::new(FontFamily::Ui, (13.0 * s).round(), false);
        let small = FontStyle::new(FontFamily::Ui, (11.5 * s).round(), false);
        let heading = FontStyle::new(FontFamily::Ui, (16.0 * s).round(), true);
        let line = s.round().max(1.0);
        let (mx, my) = self.layer_mouse(Owner::Forward);
        g.dl.rect(area, theme.dim);
        g.dl.round_rect(geo.frame, theme.overlay, 8.0 * s);
        g.dl.outline(geo.frame, theme.overlay_border, 8.0 * s, line);
        let y = baseline(g, geo.title, heading);
        g.text(geo.title.x, y, t("Add port forward"), heading, theme.text, geo.title.w);

        let button = |g: &mut Gfx<B>, rect: Rect, label: &str, selected: bool, focused: bool| {
            let color = if rect.contains(mx, my) { theme.button_hover } else if selected { theme.accent.alpha(0x38) } else { theme.surface };
            g.dl.round_rect(rect, color, 5.0 * s);
            g.dl.outline(rect, if focused || selected { theme.accent } else { theme.overlay_border }, 5.0 * s, line);
            centered(g, rect, label, ui, theme.text);
        };
        let labels = [t("Local"), t("Remote"), t("Dynamic")];
        for ((rect, label), kind) in geo.kinds.into_iter().zip(labels).zip(crate::ssh_forward_form::KINDS) {
            button(g, rect, label, form.kind == kind, form.kind_focused() && form.kind == kind);
        }

        let labels = [t("Listening address"), t("Port"), t("Destination host"), t("Destination port")];
        for (i, (slot, label)) in geo.fields.into_iter().zip(labels).take(form.field_count()).enumerate() {
            let field = &form.fields[i];
            let focused = i == form.focus;
            let label_r = Rect::new(slot.x, slot.y, slot.w, 19.0 * s);
            let y = baseline(g, label_r, small);
            g.text(label_r.x, y, label, small, theme.text_dim, label_r.w);
            let r = Rect::new(slot.x, label_r.bottom() + 2.0 * s, slot.w, 31.0 * s).snap();
            g.dl.round_rect(r, theme.surface, 5.0 * s);
            g.dl.outline(r, if focused { theme.accent } else { theme.overlay_border }, 5.0 * s, line);
            let inner = r.inset(9.0 * s, 2.0 * s);
            let y = baseline(g, inner, ui);
            let text = field.text();
            if focused {
                let offset = text.char_indices().nth(field.cursor_position().1).map_or(text.len(), |(i, _)| i);
                let head = g.measure(&text[..offset], ui);
                let x = inner.x.min(inner.right() - head - 2.0 * line);
                let first = g.dl.instances.len();
                let selection = field.selection();
                if !selection.is_empty() {
                    let a = g.measure(&text[..selection.start], ui);
                    let b = g.measure(&text[..selection.end], ui);
                    g.dl.rect(Rect::new(x + a, inner.y, b - a, inner.h), theme.accent.alpha(0x52));
                }
                let width = g.measure(text, ui);
                g.text(x, y, text, ui, theme.text, width + 1.0);
                let head = if self.top_layer() == Owner::Forward { self.compose_text(g, inner, x + head - inner.x, y, ui) } else { x + head - inner.x };
                g.dl.rect(Rect::new(inner.x + head + 1.0, inner.y + 4.0 * s, line, (inner.h - 8.0 * s).max(1.0)).snap(), theme.accent);
                g.dl.confine(first, inner);
            } else {
                g.text(inner.x, y, text, ui, theme.text, inner.w);
            }
        }

        let can_save = self.can_save_forward(form.pane);
        let box_r = Rect::new(geo.save.x, geo.save.y + (geo.save.h - 15.0 * s) * 0.5, 15.0 * s, 15.0 * s).snap();
        let checked = can_save && form.save;
        g.dl.round_rect(box_r, if checked { theme.accent } else { theme.surface }, 3.0 * s);
        g.dl.outline(box_r, if checked || can_save && (form.focus == SAVE || geo.save.contains(mx, my)) { theme.accent } else { theme.overlay_border }, 3.0 * s, line);
        if checked {
            centered(g, box_r, "✓", small, theme.on_accent);
        }
        let y = baseline(g, geo.save, ui);
        g.text(box_r.right() + 8.0 * s, y, t("Save to profile"), ui, if can_save { theme.text } else { theme.text_dim }, geo.save.w - 23.0 * s);

        if let Some(message) = form.error.or_else(|| (!can_save).then(|| t("Available for editable SSH profiles"))) {
            let y = baseline(g, geo.status, small);
            let color = if form.error.is_some() { Color::rgb(if theme.dark { 0xFF9490 } else { 0xA52320 }) } else { theme.text_dim };
            g.text(geo.status.x, y, message, small, color, geo.status.w);
        }
        button(g, geo.cancel, t("Cancel"), false, form.focus == CANCEL);
        button(g, geo.add, t("Add"), true, form.focus == ADD);
        geo.frame
    }

    fn draw_drop_hint<B: TextBackend>(&self, g: &mut Gfx<B>) {
        let Some(hint) = &self.drop_hint else { return };
        let s = self.ui();
        let theme = self.theme;
        let line = (2.0 * s).round().max(1.0);
        let radius = 6.0 * s;
        g.dl.round_rect(hint.area, theme.accent.alpha(0x1c), radius);
        g.dl.outline(hint.area, theme.accent, radius, line);
        let ui = FontStyle::new(FontFamily::Ui, (12.5 * s).round(), false);
        let label = hint.action.label();
        let w = (g.measure(&label, ui) + 20.0 * s).min(hint.area.w.max(40.0 * s));
        let h = (26.0 * s).round();
        let x = (hint.x + 14.0 * s).min(hint.area.right() - w).max(hint.area.x);
        let y = (hint.y + 18.0 * s).min(hint.area.bottom() - h).max(hint.area.y);
        let chip = Rect::new(x, y, w, h).snap();
        g.dl.round_rect(chip, theme.accent, 5.0 * s);
        centered(g, chip, &label, ui, theme.on_accent);
    }

    fn draw_ssh_host_key<B: TextBackend>(&self, g: &mut Gfx<B>, pane: Rect, panel: &crate::ssh_host_key::Panel, focused: bool) -> Rect {
        let s = self.ui();
        let theme = self.theme;
        let ui = FontStyle::new(FontFamily::Ui, (13.0 * s).round(), false);
        let heading = FontStyle::new(FontFamily::Ui, (15.0 * s).round(), true);
        let mono = FontStyle::new(FontFamily::Mono, (13.0 * s).round(), false);
        let line = s.round().max(1.0);
        let radius = 7.0 * s;
        let (mx, my) = self.layer_mouse(Owner::Authentication);
        let first = g.dl.instances.len();
        let width = panel.geometry(pane, s).body.w.max(1.0);
        let before = wrapped_info(g, &panel.text_before(), ui, width);
        let after = wrapped_info(g, &panel.text_after(), ui, width);
        panel.rows.set((before.len(), after.len()));
        *panel.button_widths.borrow_mut() = panel.buttons().iter().map(|button| (g.measure(button.label(), ui) + 28.0 * s).max(96.0 * s)).collect();
        let geo = panel.geometry(pane, s);
        let warning = theme.accent;
        g.dl.rect(pane, theme.dim);
        g.dl.round_rect(geo.frame, theme.overlay, radius);
        g.dl.outline(geo.frame, if panel.changed() { warning } else { theme.overlay_border }, radius, line);
        let y = baseline(g, geo.title, heading);
        g.text(geo.title.x, y, panel.title(), heading, theme.text, geo.title.w);
        let row_h = 18.0 * s;
        for (k, text) in before.iter().enumerate() {
            let r = Rect::new(geo.body.x, geo.body.y + k as f32 * row_h, geo.body.w, row_h);
            let y = baseline(g, r, ui);
            g.text(r.x, y, text, ui, theme.text_dim, r.w);
        }
        g.dl.round_rect(geo.fingerprint, theme.surface, 4.0 * s);
        g.dl.outline(geo.fingerprint, theme.overlay_border, 4.0 * s, line);
        let inner = geo.fingerprint.inset(8.0 * s, 0.0);
        let y = baseline(g, inner, mono);
        g.text(inner.x, y, &panel.prompt.fingerprint, mono, theme.text, inner.w);
        for (k, text) in after.iter().enumerate() {
            let r = Rect::new(geo.after.x, geo.after.y + k as f32 * row_h, geo.after.w, row_h);
            let y = baseline(g, r, ui);
            g.text(r.x, y, text, ui, theme.text_dim, r.w);
        }
        for (index, (button, kind)) in geo.buttons.iter().zip(panel.buttons()).enumerate() {
            let chosen = focused && panel.focus == index;
            let fill = if chosen { theme.accent.alpha(0x42) } else if button.contains(mx, my) { theme.button_hover } else { theme.surface };
            g.dl.round_rect(*button, fill, 5.0 * s);
            g.dl.outline(*button, if chosen { theme.accent } else { theme.overlay_border }, 5.0 * s, line);
            centered(g, *button, kind.label(), ui, theme.text);
        }
        g.dl.confine(first, pane);
        geo.frame
    }

    fn draw_ssh_auth<B: TextBackend>(&self, g: &mut Gfx<B>, pane: Rect, panel: &crate::ssh_auth::Panel, geo: crate::ssh_auth::Geometry, focused: bool, phase: Option<f32>) -> Rect {
        use crate::ssh_auth::Row;
        let s = self.ui();
        let theme = self.theme;
        let ui = FontStyle::new(FontFamily::Ui, (13.0 * s).round(), false);
        let heading = FontStyle::new(FontFamily::Ui, (15.0 * s).round(), true);
        let line = s.round().max(1.0);
        let radius = 7.0 * s;
        let (mx, my) = self.layer_mouse(Owner::Authentication);
        let first = g.dl.instances.len();
        g.dl.rect(pane, theme.dim);
        g.dl.round_rect(geo.frame, theme.overlay, radius);
        g.dl.outline(geo.frame, theme.overlay_border, radius, line);
        let y = baseline(g, geo.title, heading);
        g.text(geo.title.x, y, t("SSH authentication"), heading, theme.text, geo.title.w);
        for &(index, row) in &geo.entries {
            let y = baseline(g, row, ui);
            if panel.pending {
                let mut x = row.x;
                if let Some(phase) = phase {
                    spinner(&mut g.dl, Rect::new(x, row.y, 14.0 * s, row.h), phase, s, theme.accent);
                    x += (20.0 * s).round();
                }
                g.text(x, y, t("Waiting for the SSH server…"), ui, theme.text_dim, (row.right() - x).max(0.0));
                continue;
            }
            match &panel.rows[index] {
                Row::Text(text) => { g.text(row.x, y, text, ui, theme.text_dim, row.w); }
                Row::Link(url) => {
                    if row.contains(mx, my) { g.dl.round_rect(row, theme.button_hover, radius); }
                    let w = g.measure(url, ui).min(row.w);
                    g.text(row.x, y, url, ui, theme.accent, row.w);
                    g.dl.rect(Rect::new(row.x, y + 2.0 * s, w, line), theme.accent);
                }
                Row::Prompt(index) => {
                    let caption = row.w * 0.43;
                    let label: String = panel.challenge.prompts[*index].label.chars().filter(|c| !c.is_control()).collect();
                    g.text(row.x, y, &label, ui, theme.text, caption - 6.0 * s);
                    let field = Rect::new(row.x + caption, row.y + 2.0 * s, row.w - caption, row.h - 4.0 * s);
                    g.dl.round_rect(field, theme.surface, 4.0 * s);
                    let active = focused && panel.focus == *index;
                    g.dl.outline(field, if active { theme.accent } else { theme.overlay_border }, 4.0 * s, line);
                    let value = panel.display(*index);
                    let inner = field.inset(7.0 * s, 1.0 * s);
                    let from = g.dl.instances.len();
                    let width = g.measure(&value, ui);
                    let x = inner.x.min(inner.right() - width - 3.0 * s);
                    g.text(x, y, &value, ui, theme.text, width + 2.0 * s);
                    let mut x = x;
                    if active && !self.top_layer().covers_panes() {
                        if panel.challenge.prompts[*index].echo {
                            x = inner.x + self.compose_text(g, inner, x + width - inner.x, y, ui) - width;
                        } else { self.text_caret.set(Some(inner)); }
                    }
                    if active { g.dl.rect(Rect::new(x + width + 2.0 * s, inner.y + 4.0 * s, line, inner.h - 8.0 * s), theme.accent); }
                    g.dl.confine(from, inner);
                }
            }
        }
        if let Some(row) = geo.remember {
            let check = Rect::new(row.x, row.y + 3.0 * s, 17.0 * s, 17.0 * s);
            g.dl.round_rect(check, if panel.remember { theme.accent.alpha(0x48) } else { theme.surface }, 3.0 * s);
            let active = focused && panel.focus == panel.challenge.prompts.len();
            g.dl.outline(check, if active || panel.remember { theme.accent } else { theme.overlay_border }, 3.0 * s, line);
            if panel.remember { centered(g, check, "✓", ui, theme.text); }
            let y = baseline(g, row, ui);
            g.text(check.right() + 8.0 * s, y, t("Remember password"), ui, theme.text, row.w - 25.0 * s);
        }
        for (button, label, primary) in [(geo.submit, t("Continue"), true), (geo.cancel, t("Cancel"), false)] {
            if primary && panel.pending { continue; }
            g.dl.round_rect(button, if button.contains(mx, my) { theme.button_hover } else if primary { theme.accent.alpha(0x42) } else { theme.surface }, 5.0 * s);
            g.dl.outline(button, if primary { theme.accent } else { theme.overlay_border }, 5.0 * s, line);
            centered(g, button, label, ui, theme.text);
        }
        g.dl.confine(first, pane);
        geo.frame
    }

    fn draw_close<B: TextBackend>(&mut self, g: &mut Gfx<B>) {
        use crate::close::{CloseTarget, BUTTONS};
        let layer = Layer::Close;
        let from = self.layers.start(&mut g.dl, layer, self.close_confirm.as_ref().map(|confirm| confirm.opened_at), POP);
        let Some(geo) = self.close_geometry() else { return };
        let Some(confirm) = self.close_confirm.as_ref() else { return };
        let s = self.ui();
        let title = FontStyle::new(FontFamily::Ui, (14.0 * s).round(), true);
        let heading = match confirm.target {
            _ if self.close_probe.is_some() => t("Checking running programs…"),
            CloseTarget::Restart(_) => t("Restart this session and stop its programs?"),
            _ if confirm.ssh => t("Close with active SSH connections?"),
            CloseTarget::Workspace(_) => t("Delete this workspace and close its sessions?"),
            CloseTarget::Pane(_) => t("Close the pane? These programs are still running:"),
            CloseTarget::PaneProfile(..) => t("Change the profile and stop the current session?"),
            CloseTarget::Tabs(_) if confirm.programs.is_empty() => t("Close the pinned tab?"),
            CloseTarget::Tabs(ref reps) if reps.len() > 1 => t("Close the tabs? These programs are still running:"),
            CloseTarget::Tabs(_) => t("Close the tab? These programs are still running:"),
            CloseTarget::Window => t("Close the window? These programs are still running:"),
        };
        let heading = wrapped_info(g, heading, title, geo.title.w);
        if let Some(confirm) = self.close_confirm.as_mut() { confirm.heading = heading; }
        let Some(geo) = self.close_geometry() else { return };
        let Some(confirm) = self.close_confirm.as_ref() else { return };
        let theme = self.theme;
        let radius = (8.0 * s).round();
        let line = (1.0 * s).round().max(1.0);
        g.dl.rect(self.chrome.content, theme.shadow.alpha(0x40));
        g.dl.shadow(Rect::new(geo.frame.x, geo.frame.y + 6.0 * s, geo.frame.w, geo.frame.h), theme.shadow, radius, (18.0 * s).round());
        g.dl.round_rect(geo.frame, theme.overlay, radius);
        g.dl.outline(geo.frame, theme.overlay_border, radius, line);
        let row = (20.0 * s).round();
        for (k, text) in confirm.heading.iter().enumerate() {
            let ty = baseline(g, Rect::new(geo.title.x, geo.title.y + k as f32 * row, geo.title.w, (28.0 * s).round()), title);
            g.text(geo.title.x, ty, text, title, theme.text, geo.title.w);
        }
        let ui = FontStyle::new(FontFamily::Ui, (12.5 * s).round(), false);
        for (k, name) in confirm.programs.iter().take(geo.listed).enumerate() {
            let r = Rect::new(geo.list.x, geo.list.y + k as f32 * row, geo.list.w, row);
            let y = baseline(g, r, ui);
            g.text(r.x + (8.0 * s).round(), y, name, ui, theme.text_dim, r.w);
        }
        if confirm.programs.len() > geo.listed {
            let r = Rect::new(geo.list.x, geo.list.y + geo.listed as f32 * row, geo.list.w, row);
            let y = baseline(g, r, ui);
            g.text(r.x + (8.0 * s).round(), y, &tf("and {count} more", &[("count", &(confirm.programs.len() - geo.listed).to_string())]), ui, theme.text_dim, r.w);
        }
        let (mx, my) = self.layer_mouse(Owner::Close);
        for (i, r) in geo.buttons.iter().enumerate() {
            if self.close_probe.is_some() && i == 0 { continue; }
            let chosen = confirm.button == i || self.close_probe.is_some();
            if chosen {
                g.dl.round_rect(*r, theme.accent, (5.0 * s).round());
            } else {
                g.dl.round_rect(*r, if r.contains(mx, my) { theme.button_hover } else { theme.tab_active }, (5.0 * s).round());
                g.dl.outline(*r, theme.overlay_border, (5.0 * s).round(), line);
            }
            let label = if i == 0 && matches!(confirm.target, CloseTarget::Restart(_)) { t("Restart session") } else if i == 0 && matches!(confirm.target, CloseTarget::PaneProfile(..)) { t("Change profile") } else if i == 0 && matches!(confirm.target, CloseTarget::Workspace(_)) { t("Delete workspace") } else { t(BUTTONS[i]) };
            centered(g, *r, label, ui, if chosen { theme.on_accent } else { theme.text });
        }
        self.layers.pop(&mut g.dl, layer, from, geo.frame, 1, POP);
    }

    fn draw_chord_hint<B: TextBackend>(&mut self, g: &mut Gfx<B>, now: Instant) {
        use crate::chord_hint::{geometry, row_capacity, visible_rows};
        use crate::keymap::format_binding;

        self.sync_chord_hint();
        self.chord_hint.reveal(now);
        let opened = self.chord_hint.opened_at(now);
        let layer = Layer::ChordHint;
        let from = self.layers.start(&mut g.dl, layer, opened, TOAST_OUT);
        if opened.is_none() { return }

        let s = self.ui();
        let theme = self.theme;
        let px = (13.0 * s).round();
        let ui = FontStyle::new(FontFamily::Ui, px, false);
        let title = FontStyle::new(FontFamily::Ui, px, true);
        let line_h = [ui, title].into_iter().map(|style| {
            let m = g.metrics(style);
            (m.ascent + m.descent + 3.0 * s).ceil()
        }).fold((20.0 * s).round(), f32::max);
        let mut content = self.chrome.content;
        if self.broadcast.is_some() {
            content.h = (content.h - hint_height(s)).max(0.0);
        }
        let capacity = row_capacity(content, s, line_h);
        if capacity == 0 {
            self.layers.forget_snapshot(layer);
            return;
        }
        let continuations = self.keymap.hint_entries();
        let (shown, more) = visible_rows(continuations.len(), capacity);
        let heading = format!("{} …", format_binding(&self.keymap.pending().to_vec()));
        let mut lines = vec![(heading, title, theme.text)];
        lines.extend(continuations.iter().take(shown).map(|(remaining, action)| {
            (format!("{} — {}", format_binding(remaining), t(&action.label())), ui, theme.text)
        }));
        if more > 0 {
            lines.push((tf("{count} more", &[("count", &more.to_string())]), ui, theme.text_dim));
        }
        lines.push((t("Esc to cancel").to_owned(), ui, theme.text_dim));
        let width = lines.iter().map(|(text, style, _)| g.measure(text, *style)).fold(0.0, f32::max);
        let (r, inner) = geometry(content, s, width, line_h, lines.len() - 2);
        if inner.w <= 0.0 {
            self.layers.forget_snapshot(layer);
            return;
        }
        let radius = (8.0 * s).round();
        g.dl.shadow(Rect::new(r.x, r.y + 3.0 * s, r.w, r.h), theme.shadow, radius, (12.0 * s).round());
        g.dl.round_rect(r, theme.overlay, radius);
        g.dl.outline(r, theme.overlay_border, radius, s.round().max(1.0));
        for (i, (text, style, color)) in lines.iter().enumerate() {
            let row = Rect::new(inner.x, inner.y + i as f32 * line_h, inner.w, line_h);
            let y = baseline(g, row, *style);
            g.text(row.x, y, text, *style, *color, row.w);
        }
        self.layers.pop(&mut g.dl, layer, from, r, 0, TOAST_IN);
    }

    fn draw_crash_notice<B: TextBackend>(&mut self, g: &mut Gfx<B>) {
        let layer = Layer::CrashNotice;
        let geometry = self.crash_geometry();
        let from = self.layers.start(&mut g.dl, layer, self.layers.opened(layer, geometry.is_some()), POP);
        let Some((frame, rects)) = geometry else { return };
        let s = self.ui();
        let theme = self.theme;
        let ui = FontStyle::new(FontFamily::Ui, 13.0 * s, false);
        g.dl.round_rect(frame, theme.overlay, 8.0 * s);
        g.dl.outline(frame, theme.overlay_border, 8.0 * s, s.round().max(1.0));
        centered(g, Rect::new(frame.x, frame.y, frame.w, 34.0 * s), t("Aster closed unexpectedly"), FontStyle::new(FontFamily::Ui, 14.0 * s, true), theme.text);
        for (rect, (label, _)) in rects.into_iter().zip(crate::crash_notice::buttons()) {
            g.dl.round_rect(rect, if rect.contains(self.layer_mouse(Owner::Base).0, self.layer_mouse(Owner::Base).1) { theme.button_hover } else { theme.surface }, 4.0 * s);
            centered(g, rect, label, ui, theme.text);
        }
        self.layers.pop(&mut g.dl, layer, from, frame, 0, POP);
    }

    fn draw_workspace_offer<B: TextBackend>(&mut self, g: &mut Gfx<B>, now: std::time::Instant) {
        let s = self.ui();
        let content = self.chrome.content;
        self.retain_workspace_offers();
        let Some(offer) = self.workspace_offers.front_mut() else { return };
        let text = tf("Create workspace «{name}»", &[("name", &offer.name)]);
        let font = FontStyle::new(FontFamily::Ui, (13.0 * s).round(), false);
        let width = (g.measure(&text, font) + 28.0 * s).min((content.w - 24.0 * s).max(0.0));
        let rect = Rect::new(content.x + (content.w - width) / 2.0, content.bottom() - 46.0 * s, width, 32.0 * s).snap();
        offer.button = rect;
        offer.until.get_or_insert(now + std::time::Duration::from_secs(12));
        g.dl.round_rect(rect, self.theme.overlay, 8.0 * s);
        g.dl.outline(rect, self.theme.overlay_border, 8.0 * s, s.max(1.0));
        centered(g, rect, &text, font, self.theme.accent);
    }

    fn draw_tab_toast<B: TextBackend>(&mut self, g: &mut Gfx<B>, now: std::time::Instant) {
        let layer = Layer::Toast;
        let toast = self.tab_toast.as_ref();
        let from = self.layers.start(&mut g.dl, layer, toast.map(|toast| toast.opened_at), TOAST_OUT);
        let Some(toast) = toast else { return };
        let Some((opening, alpha, moving)) = toast.appearance(now, self.animations()) else {
            self.layers.forget_snapshot(layer);
            return;
        };
        self.motion |= moving;
        let text = &toast.text;
        let s = self.ui();
        let theme = self.theme;
        let ui = FontStyle::new(FontFamily::Ui, (13.0 * s).round(), false);
        let content = self.chrome.content;
        let spinner_space = if toast.checking { (20.0 * s).round() } else { 0.0 };
        let w = (g.measure(text, ui) + 28.0 * s + spinner_space).min((content.w - 24.0 * s).max(0.0)).round();
        let h = (32.0 * s).round();
        let r = Rect::new((content.x + (content.w - w) / 2.0).round(), content.y + (14.0 * s).round(), w, h);
        g.dl.shadow(Rect::new(r.x, r.y + 3.0 * s, r.w, r.h), theme.shadow, (8.0 * s).round(), (12.0 * s).round());
        g.dl.round_rect(r, theme.overlay, (8.0 * s).round());
        g.dl.outline(r, theme.overlay_border, (8.0 * s).round(), (1.0 * s).round().max(1.0));
        let mut label = r;
        if toast.checking && r.w > 44.0 * s {
            let area = Rect::new(r.x + (12.0 * s).round(), r.y, 14.0 * s, r.h);
            let phase = if now < toast.fade_at { self.busy.phase() } else { crate::motion::spin_phase(toast.fade_at, self.animations()) };
            spinner(&mut g.dl, area, phase, s, theme.accent);
            label.x += spinner_space;
            label.w -= spinner_space;
        }
        centered(g, label, text, ui, theme.text);
        g.dl.pop_in(from, opening, (r.x + r.w / 2.0, r.y + r.h / 2.0));
        g.dl.fade(from, alpha);
        self.layers.save(&g.dl, layer, from);
    }

    fn draw_update_notice<B: TextBackend>(&mut self, g: &mut Gfx<B>) {
        let layer = Layer::UpdateNotice;
        let from = self.layers.start(&mut g.dl, layer, self.update_notice.as_ref().map(|notice| notice.opened_at), TOAST_OUT);
        let s = self.ui();
        let title = FontStyle::new(FontFamily::Ui, (14.0 * s).round(), true);
        let ui = FontStyle::new(FontFamily::Ui, (12.5 * s).round(), false);
        let content = self.chrome.content;
        let Some(notice) = self.update_notice.as_mut() else { return };
        notice.button_widths = notice.buttons().iter().map(|b| (g.measure(b.label(notice.notes_open), ui) + 28.0 * s).ceil()).collect();
        let inner = (crate::update::notice_geometry(content, s, notice).frame.w - 28.0 * s).max(1.0);
        let spinner_space = if notice.busy() { (20.0 * s).round() } else { 0.0 };
        notice.status_lines = wrapped_info(g, &notice.status(), ui, (inner - spinner_space).max(1.0));
        let width = (inner - 20.0 * s).max(1.0);
        let key = (width, ui, g.atlas_generation(), crate::i18n::language());
        if notice.notes_shown() && notice.wrap_key != Some(key) {
            notice.wrap_key = Some(key);
            let mut wrapped = Vec::new();
            for line in crate::update::note_lines(&notice.release.notes) {
                if line.is_empty() {
                    wrapped.push(String::new());
                } else {
                    wrapped.extend(wrapped_info(g, &line, ui, width));
                }
            }
            if wrapped != notice.wrapped {
                notice.wrapped = wrapped;
                notice.notes_scroll = 0;
            }
        }
        let Some(geo) = self.update_geometry() else { return };
        let Some(notice) = self.update_notice.as_ref() else { return };
        let theme = self.theme;
        let radius = (8.0 * s).round();
        let line = (1.0 * s).round().max(1.0);
        g.dl.shadow(Rect::new(geo.frame.x, geo.frame.y + 4.0 * s, geo.frame.w, geo.frame.h), theme.shadow, radius, (16.0 * s).round());
        g.dl.round_rect(geo.frame, theme.overlay, radius);
        g.dl.outline(geo.frame, theme.overlay_border, radius, line);
        g.dl.round_rect(Rect::new(geo.frame.x, geo.frame.y + radius, (3.0 * s).round(), (geo.frame.h - 2.0 * radius).max(line)), theme.accent, (1.5 * s).round());
        let ty = baseline(g, geo.title, title);
        g.text(geo.title.x, ty, &notice.title(), title, theme.text, geo.title.w);
        let failed = matches!(notice.stage, crate::update::Stage::Failed | crate::update::Stage::ReadOnly);
        let status_ink = if failed { Color::rgb(if theme.dark { 0xFF9490 } else { 0xA52320 }) } else { theme.text_dim };
        if notice.busy() {
            let area = Rect::new(geo.status.x, geo.status.y, 14.0 * s, geo.line_h);
            draw_busy_spinner(&mut g.dl, &mut self.busy, area, s, theme.accent);
        }
        for (k, text) in notice.status_lines.iter().take(((geo.status.h / geo.line_h) as usize).max(1)).enumerate() {
            let r = Rect::new(geo.status.x + spinner_space, geo.status.y + k as f32 * geo.line_h, (geo.status.w - spinner_space).max(0.0), geo.line_h);
            let y = baseline(g, r, ui);
            g.text(r.x, y, text, ui, status_ink, r.w);
        }
        if let (Some(bar), Some(fraction)) = (geo.bar, notice.fraction()) {
            let fraction = self.busy.progress(ProgressBar::Update(notice.opened_at), fraction);
            g.dl.round_rect(bar, theme.surface, bar.h / 2.0);
            if fraction > 0.0 {
                g.dl.round_rect(Rect::new(bar.x, bar.y, (bar.w * fraction).max(bar.h).round(), bar.h), theme.accent, bar.h / 2.0);
            }
        }
        if let Some(notes) = geo.notes {
            g.dl.round_rect(notes, theme.surface, (5.0 * s).round());
            g.dl.outline(notes, theme.overlay_border, (5.0 * s).round(), line);
            let inner = notes.inset((10.0 * s).round(), (8.0 * s).round());
            g.dl.set_clip(Some(notes));
            for (k, text) in notice.visible_notes().iter().enumerate() {
                let r = Rect::new(inner.x, inner.y + k as f32 * geo.line_h, inner.w, geo.line_h);
                let y = baseline(g, r, ui);
                g.text(r.x, y, text, ui, theme.text, r.w);
            }
            g.dl.set_clip(None);
            if notice.wrapped.len() > crate::update::NOTES_VISIBLE {
                let total = notice.wrapped.len() as f32;
                let track = notes.inset(0.0, (6.0 * s).round());
                let thumb_h = (track.h * crate::update::NOTES_VISIBLE as f32 / total).max(16.0 * s);
                let thumb_y = track.y + (track.h - thumb_h) * notice.notes_scroll as f32 / (total - crate::update::NOTES_VISIBLE as f32).max(1.0);
                let w = (3.0 * s).round();
                g.dl.round_rect(Rect::new(notes.right() - w - (4.0 * s).round(), thumb_y.round(), w, thumb_h.round()), theme.overlay_border, w / 2.0);
            }
        }
        let (mx, my) = self.layer_mouse(Owner::Base);
        for (i, (button, r)) in geo.buttons.iter().enumerate() {
            let primary = i == 0;
            if primary {
                g.dl.round_rect(*r, theme.accent, (5.0 * s).round());
            } else {
                g.dl.round_rect(*r, if r.contains(mx, my) { theme.button_hover } else { theme.tab_active }, (5.0 * s).round());
                g.dl.outline(*r, theme.overlay_border, (5.0 * s).round(), line);
            }
            centered(g, *r, button.label(notice.notes_open), ui, if primary { theme.on_accent } else { theme.text });
        }
        self.layers.pop(&mut g.dl, layer, from, geo.frame, 0, TOAST_IN);
    }

    fn draw_mru<B: TextBackend>(&self, g: &mut Gfx<B>) {
        let Some((order, selected)) = self.mru.selection() else { return };
        let s = self.ui();
        let (w, h) = self.size;
        let row_h = (30.0 * s).round().max(1.0);
        let pad = (6.0 * s).round();
        let count = order.len().min(8).min(((h - 4.0 * pad) / row_h) as usize);
        if count == 0 || w < 6.0 * pad {
            return;
        }
        let first = selected.saturating_sub(count / 2).min(order.len() - count);
        let width = (320.0 * s).round().min(w - 2.0 * pad);
        let height = count as f32 * row_h + 2.0 * pad;
        let frame = Rect::new(((w - width) / 2.0).round(), ((h - height) / 2.0).round(), width, height);
        let radius = (8.0 * s).round();
        let theme = self.theme;
        g.dl.shadow(Rect::new(frame.x, frame.y + 4.0 * s, width, height), theme.shadow, radius, (14.0 * s).round());
        g.dl.round_rect(frame, theme.overlay, radius);
        g.dl.outline(frame, theme.overlay_border, radius, (1.0 * s).round().max(1.0));
        let ui = FontStyle::new(FontFamily::Ui, (13.0 * s).round(), false);
        for (i, key) in order[first..first + count].iter().enumerate() {
            let Some(tab) = self.tabs.iter().position(|tab| tab.key == *key) else { continue };
            let row = Rect::new(frame.x + pad, frame.y + pad + row_h * i as f32, width - 2.0 * pad, row_h);
            if first + i == selected {
                g.dl.round_rect(row, theme.accent.alpha(0x38), (4.0 * s).round());
            }
            let y = baseline(g, row, ui);
            g.text(row.x + pad, y, &self.tab_title(tab), ui, theme.text, row.w - 2.0 * pad);
        }
    }

    fn menu_shortcut(&self, menu: &crate::menu::Menu, i: usize) -> String {
        menu.shortcut_action(i).and_then(|action| self.keymap.bindings_of(action).next()).map(crate::keymap::format_binding).unwrap_or_default()
    }

    fn measure_menu<B: TextBackend>(&mut self, g: &mut Gfx<B>) {
        let s = self.ui();
        let ui = FontStyle::new(FontFamily::Ui, (12.5 * s).round(), false);
        let small = FontStyle::new(FontFamily::Ui, (11.0 * s).round(), false);
        let Some(menu) = self.menu.as_ref() else { return };
        let mut widest = 0.0f32;
        for (i, entry) in menu.entries.iter().enumerate() {
            widest = widest.max(g.measure(entry.shown_label(), ui) + g.measure(&self.menu_shortcut(menu, i), small));
        }
        let width = (widest + 3.0 * (12.0 * s).round() + 2.0 * crate::menu::PAD * s).ceil() + 1.0;
        if let Some(menu) = self.menu.as_mut() { menu.width = width; }
    }

    fn draw_menu<B: TextBackend>(&mut self, g: &mut Gfx<B>, now: std::time::Instant) {
        use crate::menu::{item_progress, Entry};
        let layer = Layer::Menu;
        let menu = self.menu.as_ref();
        let from = self.layers.start(&mut g.dl, layer, menu.map(|menu| menu.opened_at), POP);
        if menu.is_none() { return; }
        self.measure_menu(g);
        let Some(menu) = self.menu.as_ref() else { return };
        let Some(geo) = self.menu_geometry() else { return };
        let phase = self.layers.progress(layer, UNFOLD);
        let unfolded = geo.unfolded(phase);
        let animate = self.animations();
        self.motion |= self.hover_state.menu.aim(menu.selected, animate, now);
        let s = self.ui();
        let theme = self.theme;
        let radius = (7.0 * s).round();
        g.dl.shadow(Rect::new(geo.frame.x, geo.frame.y + 4.0 * s, geo.frame.w, geo.frame.h), theme.shadow, radius, (14.0 * s).round());
        g.dl.round_rect(geo.frame, theme.overlay, radius);
        g.dl.outline(geo.frame, theme.overlay_border, radius, (1.0 * s).round().max(1.0));
        if phase < 1.0 {
            g.dl.refit(from, geo.frame, unfolded);
        }
        let separators = g.dl.instances.len();
        for r in &geo.separators {
            g.dl.rect(*r, theme.overlay_border);
        }
        if phase < 1.0 {
            g.dl.confine(separators, unfolded);
        }
        let ui = FontStyle::new(FontFamily::Ui, (12.5 * s).round(), false);
        let small = FontStyle::new(FontFamily::Ui, (11.0 * s).round(), false);
        for (k, (i, r)) in geo.rows.iter().enumerate() {
            let Some(entry @ Entry::Item { enabled, .. }) = menu.entries.get(*i) else { continue };
            let row = g.dl.instances.len();
            if let Some(fill) = hover_fill(&self.hover_state.menu, *i, now, theme.accent.alpha(0x38)) {
                g.dl.round_rect(*r, fill, (4.0 * s).round());
            }
            let ink = if *enabled { theme.text } else { theme.text_dim.alpha(0x80) };
            let hint = self.menu_shortcut(menu, *i);
            let hint_w = if hint.is_empty() { 0.0 } else { g.measure(&hint, small) };
            let pad = (12.0 * s).round();
            let y = baseline(g, *r, ui);
            g.text(r.x + pad, y, entry.shown_label(), ui, ink, (r.w - hint_w - 3.0 * pad).max(0.0));
            if hint_w > 0.0 {
                let hy = baseline(g, *r, small);
                g.text(r.right() - pad - hint_w, hy, &hint, small, if *enabled { theme.text_dim } else { ink }, hint_w + 1.0);
            }
            if phase < 1.0 {
                let t = item_progress(menu.opened_at, now, k);
                let offset = if geo.opens_up { 4.0 * s } else { -4.0 * s };
                g.dl.nudge(row, 0.0, offset * (1.0 - t));
                g.dl.fade(row, t);
                g.dl.confine(row, unfolded);
            }
        }
        self.layers.save(&g.dl, layer, from);
    }

    fn draw_sliding_files<B: TextBackend>(&mut self, g: &mut Gfx<B>, now: Instant) {
        if self.files.as_ref().is_some_and(|f| !self.panes.contains_key(&f.pane)) {
            self.close_files();
        }
        let content = self.chrome.content;
        let open = self.files.is_some();
        let animate = self.animations();
        let width = self.panel_motion.files.update(open.then_some((content.w, content)), animate, now, &mut self.motion);
        let Some((full, rect)) = self.panel_motion.files.content else {
            self.panel_motion.closed_files = None;
            self.file_labels.truncate(0);
            self.hover_state.files = Default::default();
            return;
        };
        if width <= 0.0 { return; }
        let address_font = FontStyle::new(FontFamily::Ui, (13.0 * self.ui()).round(), false);
        if let Some(page) = self.files.as_mut().filter(|page| page.crumb_widths.is_empty() && !page.path.is_empty()) {
            page.crumb_widths = crate::files::breadcrumbs(&page.path).iter().map(|crumb| g.measure(&crumb.label, address_font)).collect();
        }
        let Some(page) = self.files.as_ref().or(self.panel_motion.closed_files.as_ref()) else { return };
        let mut geo = crate::files::geometry(rect, self.ui(), page, &self.transfers_of(page.pane), self.shell_directory(page.pane).is_some());
        let max_scroll = (geo.height - geo.list.h).max(0.0);
        let scroll = self.list_motion.files.sample(geo.scroll, max_scroll, animate, now, &mut self.motion);
        let (mx, my) = self.layer_mouse(Owner::Base);
        geo.present_rows(self.ui(), page.rows(), scroll);
        let hot = if open && geo.list.contains(mx, my) {
            geo.rows.iter().find(|(_, r)| r.contains(mx, my)).map(|(row, _)| *row)
        } else {
            None
        };
        self.motion |= self.hover_state.files.aim(hot, animate, now);
        if let Some(page) = self.files.as_mut() { page.scroll = geo.scroll; }
        let Some(page) = self.files.as_ref().or(self.panel_motion.closed_files.as_ref()) else { return };
        let pane = page.pane;
        let from = g.dl.instances.len();
        self.draw_files(g, rect, &geo, open, now);
        self.draw_file_transfers(g, pane, &geo, open);
        if width < full {
            g.dl.shift(from, full - width, 0.0);
            g.dl.confine(from, Rect::new(rect.right() - width, rect.y, width, rect.h));
        }
    }

    fn draw_files<B: TextBackend>(&mut self, g: &mut Gfx<B>, content: Rect, geo: &crate::files::FilesGeometry, open: bool, now: Instant) {
        use crate::files::Prompt;
        let Some(page) = self.files.as_ref().or(self.panel_motion.closed_files.as_ref()) else { return };
        let s = self.ui();
        let theme = self.theme;
        let line = (1.0 * s).round().max(1.0);
        let radius = (6.0 * s).round();
        let (mx, my) = if open { self.layer_mouse(Owner::Base) } else { (-1.0, -1.0) };
        g.dl.rect(content, theme.surface);
        let title = FontStyle::new(FontFamily::Ui, (17.0 * s).round(), true);
        let ui = FontStyle::new(FontFamily::Ui, (13.0 * s).round(), false);
        let small = FontStyle::new(FontFamily::Ui, (11.5 * s).round(), false);
        let ty = baseline(g, geo.title, title);
        g.text(geo.title.x, ty, &tf("Files on {host}", &[("host", &page.host)]), title, theme.text, geo.title.w);
        if geo.close.contains(mx, my) {
            g.dl.round_rect(geo.close, theme.button_hover, radius);
        }
        centered(g, geo.close, G_CLOSE, FontStyle::new(FontFamily::Icons, (10.0 * s).round(), false), theme.text);
        for (r, label) in [(Some(geo.transfer_button), t("Transfers")), (geo.shell_directory, t("Shell folder"))] {
            if let Some(r) = r {
                self.draw_transfer_button(g, r, label, true, (mx, my));
            }
        }

        let caret_h = (16.0 * s).round();
        let field = |g: &mut Gfx<B>, r: Rect, text: &str, placeholder: &str, focused: bool, id: Field| {
            g.dl.round_rect(r, theme.overlay, radius);
            g.dl.outline(r, if focused { theme.accent } else { theme.overlay_border }, radius, line);
            let inner = r.inset((10.0 * s).round(), 0.0);
            let y = baseline(g, inner, ui);
            if text.is_empty() && !(focused && !self.preedit.is_empty()) {
                g.text(inner.x, y, placeholder, ui, theme.text_dim, inner.w);
            }
            let w = self.field_text(g, (open && focused).then_some(id), inner, text, y, ui);
            if focused {
                g.dl.rect(Rect::new(inner.x + w + 1.0, r.y + ((r.h - caret_h) / 2.0).round(), line, caret_h), theme.accent);
            }
        };
        let (path_text, path_hint, editing) = match &page.prompt {
            Some(Prompt::NewFolder(t)) => (t.as_str(), crate::i18n::t("New folder name").to_owned(), true),
            Some(Prompt::Rename { text, .. }) => (text.as_str(), t("New name").to_owned(), true),
            Some(Prompt::GoTo(t)) => (t.as_str(), crate::i18n::t("Go to folder").to_owned(), true),
            Some(Prompt::Upload(t)) => (t.as_str(), crate::i18n::t("Local file to upload").to_owned(), true),
            Some(Prompt::Delete { name, dir: true }) => ("", tf("Delete the folder {name} and everything in it? Enter to delete, Esc to keep", &[("name", name)]), false),
            Some(Prompt::Delete { name, .. }) => ("", tf("Delete {name}? Enter to delete, Esc to keep", &[("name", name)]), false),
            Some(Prompt::Chmod { text, dir, .. }) => (text.as_str(), if *dir { t("Permissions in octal, applied to everything inside").to_owned() } else { t("Permissions in octal, for example 644").to_owned() }, true),
            None => (page.path.as_str(), t("Loading").to_owned(), false),
        };
        if geo.crumbs.is_empty() {
            field(g, geo.path, path_text, &path_hint, editing, Field::FilePrompt(page.pane));
        } else {
            g.dl.round_rect(geo.path, theme.overlay, radius);
            g.dl.outline(geo.path, theme.overlay_border, radius, line);
            g.dl.set_clip(Some(geo.path));
            for (position, (i, crumb, rect)) in geo.crumbs.iter().enumerate() {
                let focused = page.crumb == Some(*i);
                if focused || rect.contains(mx, my) {
                    g.dl.round_rect(*rect, if focused { theme.accent.alpha(0x38) } else { theme.button_hover }, (4.0 * s).round());
                }
                if focused { g.dl.outline(*rect, theme.accent, (4.0 * s).round(), line); }
                let inside = rect.inset((6.0 * s).round(), 0.0);
                let y = baseline(g, inside, ui);
                if g.measure(&crumb.label, ui) > inside.w {
                    let width = (inside.w - g.measure("…", ui)).max(0.0);
                    let hidden = g.measure(&crumb.label, ui) - width;
                    let mut at = g.hit(&crumb.label, ui, hidden);
                    while at < crumb.label.len() && g.measure(&crumb.label[at..], ui) > width {
                        at += crumb.label[at..].chars().next().unwrap().len_utf8();
                    }
                    g.text(inside.x, y, &format!("…{}", &crumb.label[at..]), ui, theme.text, inside.w);
                } else {
                    g.text(inside.x, y, &crumb.label, ui, theme.text, inside.w);
                }
                if position == 0 && *i > 0 {
                    centered(g, Rect::new(geo.path.x, rect.y, rect.x - geo.path.x, rect.h), "…", small, theme.text_dim);
                } else if position > 0 {
                    centered(g, Rect::new(rect.x - (5.0 * s).round(), rect.y, (7.0 * s).round(), rect.h), "›", small, theme.text_dim);
                }
            }
            g.dl.set_clip(None);
        }
        if matches!(page.prompt, Some(Prompt::Delete { .. })) {
            g.dl.outline(geo.path, Color::rgb(0xD9534F), radius, line);
        }
        field(g, geo.filter, &page.query, t("Filter"), page.prompt.is_none() && page.crumb.is_none(), Field::FileFilter(page.pane));

        let name_x = geo.list.x + (40.0 * s).round();
        let icons = FontStyle::new(FontFamily::Icons, (15.0 * s).round(), false);
        for ((column, r), label) in geo.columns.iter().zip([t("Name"), t("Permissions"), t("Size"), t("Modified")]) {
            if r.contains(mx, my) { g.dl.round_rect(*r, theme.button_hover, radius); }
            let active = *column == page.sort;
            let label = if active { format!("{} {}", label, if page.descending { "↓" } else { "↑" }) } else { label.to_owned() };
            let x = if *column == crate::files::SortColumn::Name { name_x } else { (r.right() - 10.0 * s - g.measure(&label, small)).max(r.x) };
            let y = baseline(g, *r, small);
            g.text(x, y, &label, small, if active { theme.accent } else { theme.text_dim }, r.right() - x);
        }
        g.dl.set_clip(Some(geo.list));
        let mut visible = 0;
        for (row, r) in &geo.rows {
            let r = *r;
            if page.selected_row(*row) {
                g.dl.round_rect(r, theme.accent.alpha(0x30), radius);
            } else if let Some(fill) = hover_fill(&self.hover_state.files, *row, now, theme.button_hover) {
                g.dl.round_rect(r, fill, radius);
            }
            let y = baseline(g, r, ui);
            let icon = Rect::new(r.x + (14.0 * s).round(), r.y + ((r.h - 14.0 * s) / 2.0).round(), (16.0 * s).round(), (14.0 * s).round());
            if page.is_up(*row) {
                centered(g, icon, "\u{E74A}", icons, theme.text_dim);
                g.text(name_x, y, crate::files::UP, ui, theme.text, r.w);
                continue;
            }
            let Some(entry) = page.entry(*row) else { continue };
            centered(g, icon, if entry.dir { "\u{E8B7}" } else { "\u{E8A5}" }, icons, if entry.dir { theme.accent } else { theme.text_dim });
            let name_w = (geo.columns[0].1.right() - name_x - 8.0 * s).max(0.0);
            let link;
            let name = if entry.link {
                link = format!("{} \u{2192}", entry.name);
                &link
            } else { &entry.name };
            g.text(name_x, y, name, ui, theme.text, name_w);
            let data = self.file_labels.row(visible, entry);
            visible += 1;
            for ((_, column), text) in geo.columns[1..].iter().zip(data) {
                let Some(text) = text else { continue };
                let w = (g.measure(text, small) + 1.0).min(column.w - 10.0 * s);
                let y = baseline(g, r, small);
                g.text(column.right() - w - 10.0 * s, y, text, small, theme.text_dim, w);
            }
        }
        self.file_labels.truncate(visible);
        g.dl.set_clip(None);
        let status = if page.loading && page.entries.is_empty() {
            Some((t("Loading").to_owned(), theme.text_dim))
        } else if let Some(e) = &page.error {
            Some((e.clone(), Color::rgb(0xD9534F)))
        } else if page.rows() == 0 {
            Some((if page.query.is_empty() { t("This folder is empty").to_owned() } else { t("Nothing matches the filter").to_owned() }, theme.text_dim))
        } else {
            None
        };
        if let Some((text, color)) = status {
            centered(g, Rect::new(geo.list.x, geo.list.y, geo.list.w, (60.0 * s).round()), &text, ui, color);
        }
    }

    fn draw_file_transfers<B: TextBackend>(&mut self, g: &mut Gfx<B>, pane: PaneId, geo: &crate::files::FilesGeometry, open: bool) {
        use crate::files::TransferState;
        let s = self.ui();
        let theme = self.theme;
        let radius = (6.0 * s).round();
        let ui = FontStyle::new(FontFamily::Ui, (13.0 * s).round(), false);
        let small = FontStyle::new(FontFamily::Ui, (11.5 * s).round(), false);
        let (mx, my) = self.layer_mouse(Owner::Base);
        if let Some([header, clear, close]) = geo.history {
            for r in [header, clear, close] {
                if open && r.contains(mx, my) { g.dl.round_rect(r, theme.button_hover, radius); }
            }
            let icons = FontStyle::new(FontFamily::Icons, (11.0 * s).round(), false);
            let collapsed = self.files.as_ref().is_some_and(|p| p.history_collapsed);
            centered(g, Rect::new(header.x, header.y, header.h, header.h), if collapsed { "\u{E76C}" } else { "\u{E70D}" }, icons, theme.text_dim);
            let y = baseline(g, header, ui);
            g.text(header.x + header.h, y, t("Transfer history"), ui, theme.text, header.w - header.h);
            centered(g, clear, t("Clear"), small, theme.text);
            centered(g, close, G_CLOSE, icons, theme.text);
        }
        for (id, r) in &geo.transfers {
            let Some(t) = self.transfers.get(*id).filter(|t| t.pane == pane) else { continue };
            if open && r.contains(mx, my) {
                g.dl.round_rect(*r, theme.button_hover, radius);
            }
            let pad = (12.0 * s).round();
            let bar = Rect::new(r.x + pad, r.bottom() - (6.0 * s).round(), r.w - 2.0 * pad, (3.0 * s).round().max(2.0));
            let target = if t.total > 0 { (t.done as f32 / t.total as f32).clamp(0.0, 1.0) } else { 0.0 };
            let fraction = self.busy.progress(ProgressBar::Transfer(*id), target);
            let color = match &t.state {
                TransferState::Editing { .. } => theme.accent,
                TransferState::Failed(_) => Color::rgb(0xD9534F),
                _ => theme.text_dim,
            };
            let state = format!("{}  ·  {}", t.description(), t.action_label());
            g.dl.round_rect(bar, theme.overlay_border, bar.h / 2.0);
            if fraction > 0.0 {
                g.dl.round_rect(Rect::new(bar.x, bar.y, (bar.w * fraction).max(bar.h), bar.h), if matches!(t.state, TransferState::Failed(_)) { Color::rgb(0xD9534F) } else { theme.accent }, bar.h / 2.0);
            }
            let y = r.y + (17.0 * s).round();
            let arrow = if t.edit { "\u{270E}" } else if t.upload { "\u{2191}" } else { "\u{2193}" };
            let label = format!("{arrow} {}", t.name);
            let lw = g.text(r.x + pad, y, &label, ui, theme.text, r.w * 0.45);
            let mut x = r.x + pad + lw + (14.0 * s).round();
            let mut width = r.w - lw - 3.0 * pad;
            if matches!(t.state, TransferState::Running) && width >= 24.0 * s {
                let area = Rect::new(x, r.y, 14.0 * s, (bar.y - r.y).max(0.0));
                draw_busy_spinner(&mut g.dl, &mut self.busy, area, s, theme.accent);
                let reserve = (20.0 * s).round();
                x += reserve;
                width -= reserve;
            }
            g.text(x, y, &state, small, color, width.max(0.0));
        }
        let top = if geo.shell_directory.is_some() {
            t("Tab focus path  ·  ← / → select folder  ·  Ctrl-L go to folder  ·  Ctrl-Shift-L shell folder")
        } else {
            t("Tab focus path  ·  ← / → select folder  ·  Ctrl-L go to folder")
        };
        let bottom = t("Enter open  ·  Ctrl-D download  ·  F4 edit  ·  F2 rename  ·  F7 new folder  ·  F9 permissions  ·  Del delete  ·  Ctrl-U or drop to upload");
        for (i, hint) in [top, bottom].into_iter().enumerate() {
            let half = geo.hint.h / 2.0;
            let y = baseline(g, Rect::new(geo.hint.x, geo.hint.y + i as f32 * half, geo.hint.w, half), small);
            g.text(geo.hint.x, y, hint, small, theme.text_dim, geo.hint.w);
        }
    }

    fn draw_transfer_button<B: TextBackend>(&self, g: &mut Gfx<B>, rect: Rect, label: &str, enabled: bool, (mx, my): (f32, f32)) {
        let s = self.ui();
        let theme = self.theme;
        let radius = (5.0 * s).round();
        let style = FontStyle::new(FontFamily::Ui, (12.0 * s).round(), false);
        g.dl.round_rect(rect, if enabled && rect.contains(mx, my) { theme.button_hover } else { theme.surface }, radius);
        g.dl.outline(rect, theme.overlay_border, radius, s.round().max(1.0));
        let inner = rect.inset((4.0 * s).round(), 0.0);
        let w = g.measure(label, style).min(inner.w);
        let y = baseline(g, inner, style);
        g.text((inner.x + (inner.w - w) / 2.0).round(), y, label, style, if enabled { theme.text } else { theme.text_dim }, inner.w);
    }

    fn draw_global_transfers<B: TextBackend>(&mut self, g: &mut Gfx<B>, content: Rect) {
        use crate::files::TransferState;
        let layer = Layer::Transfers;
        let geo = self.global_transfer_geometry();
        let from = self.layers.start(&mut g.dl, layer, self.layers.opened(layer, geo.is_some()), POP);
        let Some(geo) = geo else { return };
        let theme = self.theme;
        let s = self.ui();
        let radius = (8.0 * s).round();
        let line = s.round().max(1.0);
        let mouse = self.layer_mouse(Owner::Transfers);
        let title = FontStyle::new(FontFamily::Ui, (17.0 * s).round(), true);
        let ui = FontStyle::new(FontFamily::Ui, (13.0 * s).round(), false);
        let small = FontStyle::new(FontFamily::Ui, (11.5 * s).round(), false);
        g.dl.rect(content, theme.dim);
        g.dl.shadow(geo.frame, theme.shadow, radius, (18.0 * s).round());
        g.dl.round_rect(geo.frame, theme.overlay, radius);
        g.dl.outline(geo.frame, theme.overlay_border, radius, line);
        let ty = baseline(g, geo.title, title);
        g.text(geo.title.x, ty, t("SFTP transfers"), title, theme.text, geo.title.w);
        if geo.close.contains(mouse.0, mouse.1) {
            g.dl.round_rect(geo.close, theme.button_hover, radius);
        }
        centered(g, geo.close, G_CLOSE, FontStyle::new(FontFamily::Icons, (10.0 * s).round(), false), theme.text);
        let selected = self.global_transfer_selected();
        g.dl.set_clip(Some(geo.list));
        if self.transfers.is_empty() {
            centered(g, geo.list, t("No file transfers"), ui, theme.text_dim);
        }
        for row in &geo.rows {
            let Some(transfer) = self.transfers.get(row.id) else { continue };
            let full = Rect::new(geo.list.x, row.details.y, geo.list.w, row.details.h);
            if selected == Some(row.id) {
                g.dl.round_rect(full, theme.accent.alpha(0x24), (5.0 * s).round());
            }
            let x = row.details.x + (8.0 * s).round();
            let w = (row.details.right() - x).max(0.0);
            let arrow = if transfer.edit { "✎" } else if transfer.upload { "↑" } else { "↓" };
            let label = format!("{arrow} {}  ·  {}", transfer.name, transfer.host);
            g.text(x, row.details.y + (17.0 * s).round(), &label, ui, theme.text, w);
            let color = if matches!(transfer.state, TransferState::Failed(_)) { Color::rgb(0xD9534F) } else { theme.text_dim };
            g.text(x, row.details.y + (34.0 * s).round(), &transfer.description(), small, color, w);
            let bar = Rect::new(x, row.details.bottom() - (6.0 * s).round(), w, (2.0 * s).round().max(1.0));
            if matches!(transfer.state, TransferState::Running) {
                g.dl.round_rect(bar, theme.overlay_border, bar.h / 2.0);
                let target = if transfer.total > 0 { (transfer.done as f32 / transfer.total as f32).clamp(0.0, 1.0) } else { 0.0 };
                let fraction = self.busy.progress(ProgressBar::Transfer(row.id), target);
                if fraction > 0.0 { g.dl.round_rect(Rect::new(bar.x, bar.y, bar.w * fraction, bar.h), theme.accent, bar.h / 2.0); }
            }
            if self.panes.contains_key(&transfer.pane) {
                self.draw_transfer_button(g, row.source, t("Open tab"), true, mouse);
            }
            self.draw_transfer_button(g, row.action, transfer.action_label(), true, mouse);
            if selected == Some(row.id) && self.transfer_action_focused() {
                g.dl.outline(row.action, theme.accent, (5.0 * s).round(), line);
            }
        }
        g.dl.set_clip(None);
        if !self.transfers.is_empty() {
            let y = baseline(g, geo.hint, small);
            g.text(geo.hint.x, y, t("↑ / ↓ select  ·  Tab focus action  ·  Enter activate  ·  Esc close"), small, theme.text_dim, geo.hint.w);
        }
        self.layers.pop(&mut g.dl, layer, from, geo.frame, 1, POP);
    }

    fn draw_profile_tree_row<B: TextBackend>(&self, g: &mut Gfx<B>, page: &crate::settings::SettingsPage, tree: &crate::profiles_page::TreeRow, rect: Rect, (selected, (mx, my)): (bool, (f32, f32)), controls: &mut crate::control_motion::Frame<'_>) {
        use crate::profiles_page::{layout::row_action, TreeKind};
        let theme = self.theme;
        let s = self.ui();
        let ui = FontStyle::new(FontFamily::Ui, (13.5 * s).round(), false);
        let small = FontStyle::new(FontFamily::Ui, (11.5 * s).round(), false);
        let bold = FontStyle::new(FontFamily::Ui, (13.0 * s).round(), true);
        let line = s.round().max(1.0);
        let action = row_action(rect, s);
        let mut x = rect.x + (14.0 * s).round() + tree.indent(s).min(rect.w * 0.25);
        let hint = selected.then_some(page.notice.as_deref()).flatten();
        let action_button = |g: &mut Gfx<B>, label: &str| {
            g.dl.round_rect(action, if action.contains(mx, my) { theme.button_hover } else { theme.overlay }, 5.0 * s);
            g.dl.outline(action, theme.overlay_border, 5.0 * s, line);
            centered(g, action, label, small, theme.text);
        };
        match &tree.kind {
            TreeKind::Profile(k) => {
                let profile = &page.profiles[*k];
                let size = (26.0 * s).round();
                let mark = Rect::new(x, rect.y + (rect.h - size) * 0.5, size, size).snap();
                g.dl.round_rect(mark, Color::rgb(profile.tint), (5.0 * s).round());
                let font = FontStyle::new(FontFamily::Ui, (if profile.badge.chars().count() > 2 { 9.0 } else { 11.0 } * s).round(), true);
                let background = Rgb { r: (profile.tint >> 16) as u8, g: (profile.tint >> 8) as u8, b: profile.tint as u8 };
                let ink = crate::theme::ensure_contrast(Rgb { r: 255, g: 255, b: 255 }, background, 4.5);
                let badge_width = g.measure(&profile.badge, font).min(mark.w);
                let by = baseline(g, mark, font);
                g.text(mark.x + (mark.w - badge_width) * 0.5, by, &profile.badge, font, color(ink), mark.w);
                x = mark.right() + (10.0 * s).round();
                let mut right = action.x - 8.0 * s;
                for (enabled, text, accent) in [(profile.default, t("Default"), true), (profile.hidden, t("Hidden"), false), (profile.source.is_some(), t("Built in"), false)] {
                    if !enabled {
                        continue;
                    }
                    let w = g.measure(text, small) + 12.0 * s;
                    if right - w < x + 62.0 * s {
                        continue;
                    }
                    let tag = Rect::new(right - w, rect.y + 5.0 * s, w, 20.0 * s).snap();
                    g.dl.round_rect(tag, if accent { theme.accent.alpha(0x30) } else { theme.overlay }, 4.0 * s);
                    if !accent { g.dl.outline(tag, theme.overlay_border, 4.0 * s, s.round().max(1.0)); }
                    centered(g, tag, text, small, if accent { theme.text } else { theme.text_dim });
                    right = tag.x - 5.0 * s;
                }
                let label = Rect::new(x, rect.y + 3.0 * s, (right - x).max(0.0), rect.h * 0.51);
                let y = baseline(g, label, ui);
                g.text(x, y, &profile.name, ui, if profile.hidden { theme.text_dim } else { theme.text }, label.w);
                let detail = Rect::new(x, label.bottom() - s, (action.x - x - 8.0 * s).max(0.0), rect.bottom() - label.bottom() - 3.0 * s);
                let y = baseline(g, detail, small);
                let text = if profile.hidden && profile.default { t("The + button still opens this profile") } else { profile.detail_text() };
                g.text(x, y, hint.unwrap_or(text), small, if hint.is_some() { theme.accent } else { theme.text_dim }, detail.w);
                action_button(g, "▶");
            }
            TreeKind::Header(header) => {
                let open = page.searching() || !page.collapsed.contains(header);
                let angle = controls.angle(crate::control_motion::Control::Group(false, header.clone()), open);
                g.dl.chevron((x + 4.0 * s, rect.y + rect.h * 0.5), 8.0 * s, angle, 1.5 * s, theme.text_dim);
                x += 20.0 * s;
                let group = header.group_index(&page.groups).map(|i| &page.groups[i]);
                if let Some(group) = group {
                    x = self.draw_profile_group_mark(g, rect, x, group, bold);
                    action_button(g, t("Edit"));
                } else if let crate::profiles_page::Header::Source(source) = header {
                    action_button(g, if self.config.builtin_profiles.show && source.enabled(&self.config.builtin_profiles) { t("Hide") } else { t("Show") });
                }
                let end = if matches!(header, crate::profiles_page::Header::Ungrouped) { rect.right() } else { action.x } - 10.0 * s;
                let y = baseline(g, rect, bold);
                let w = g.text(x, y, header.label(&page.groups), bold, theme.text, (end - x).max(0.0));
                if let Some(notice) = hint {
                    let x = x + w + 10.0 * s;
                    let y = baseline(g, rect, small);
                    g.text(x, y, notice, small, theme.accent, (end - x).max(0.0));
                }
            }
            TreeKind::DefaultsHeader => {
                let y = baseline(g, rect, bold);
                g.text(x, y, t("Defaults for each type"), bold, theme.accent, rect.right() - x);
            }
            TreeKind::NewProfile | TreeKind::NewGroup => {
                let plus = Rect::new(x, rect.y, 16.0 * s, rect.h);
                centered(g, plus, G_PLUS, FontStyle::new(FontFamily::Icons, (11.0 * s).round(), false), theme.accent);
                x = plus.right() + 7.0 * s;
                let y = baseline(g, rect, ui);
                let label = if matches!(tree.kind, TreeKind::NewProfile) { t("Create") } else { t("New group") };
                g.text(x, y, label, ui, theme.text, rect.right() - x);
            }
            TreeKind::Defaults(kind) => {
                let y = baseline(g, rect, ui);
                let w = g.text(x, y, kind.label(), ui, theme.text, rect.w);
                if let Some(notice) = hint {
                    let nx = x + w + 10.0 * s;
                    let y = baseline(g, rect, small);
                    g.text(nx, y, notice, small, theme.accent, (action.x - nx).max(0.0));
                }
                action_button(g, t("Edit"));
            }
        }
    }

    fn draw_editor_field<B: TextBackend>(&self, g: &mut Gfx<B>, slot: Rect, field: (&str, &str), control: ProfileFieldControl, focused: bool, id: Option<Field>) {
        use crate::profiles_page::layout::{choice_trigger, field_control};
        let s = self.ui();
        let theme = self.theme;
        let ui = FontStyle::new(FontFamily::Ui, (13.0 * s).round(), false);
        let small = FontStyle::new(FontFamily::Ui, (11.5 * s).round(), false);
        let label = Rect::new(slot.x, slot.y, slot.w, 19.0 * s);
        let y = baseline(g, label, small);
        g.text(label.x, y, field.0, small, if focused { theme.text } else { theme.text_dim }, label.w);
        let r = field_control(slot, s);
        g.dl.round_rect(r, theme.surface, 5.0 * s);
        g.dl.outline(r, if focused { theme.accent } else { theme.overlay_border }, 5.0 * s, if focused { (1.5 * s).round() } else { s.round() }.max(1.0));
        let mut inner = r.inset(9.0 * s, 2.0 * s);
        if field.0 == t("Color") {
            inner = color_field(g, inner, field.1, theme, s);
        }
        if matches!(control, ProfileFieldControl::Picker) {
            g.dl.chevron((inner.right() - 5.0 * s, r.y + r.h * 0.5), 8.0 * s, 0.0, (1.4 * s).max(1.0), theme.text_dim);
            inner.w = (inner.w - 18.0 * s).max(0.0);
        } else if let ProfileFieldControl::Choice { expanded, .. } = control {
            let (mx, my) = self.layer_mouse(Owner::Settings);
            let arrow = choice_trigger(r, s);
            if expanded || arrow.contains(mx, my) {
                g.dl.round_rect(arrow.inset(2.0 * s, 3.0 * s), theme.button_hover, 4.0 * s);
            }
            g.dl.chevron((arrow.x + arrow.w * 0.5, arrow.y + arrow.h * 0.5), 8.0 * s, if expanded { -90.0 } else { 90.0 }, (1.4 * s).max(1.0), theme.text_dim);
            inner.w = (arrow.x - inner.x).max(0.0);
        }
        let y = baseline(g, inner, ui);
        if focused && matches!(control, ProfileFieldControl::Text | ProfileFieldControl::Choice { editable: true, expanded: false }) {
            let first = g.dl.instances.len();
            let w = g.measure(field.1, ui);
            let caret = s.round().max(1.0);
            let x = inner.x.min(inner.right() - w - caret - 1.0);
            let caret_x = if id.is_some() && self.primary.enabled {
                inner.x + self.field_text(g, id, inner, field.1, y, ui)
            } else {
                let end = x + g.text(x, y, field.1, ui, theme.text, w + 1.0);
                inner.x + self.compose_field(g, id.map(|id| (id, field.1)), inner, end - inner.x, y, ui)
            };
            g.dl.rect(Rect::new(caret_x + 1.0, r.y + (r.h - 16.0 * s) * 0.5, caret, 16.0 * s), theme.accent);
            g.dl.confine(first, inner);
        } else {
            self.field_text(g, id, inner, field.1, y, ui);
        }
    }

    fn draw_profile_editor<B: TextBackend>(&self, g: &mut Gfx<B>, area: Rect, page: &crate::settings::SettingsPage, controls: &mut crate::control_motion::Frame<'_>) -> Option<Rect> {
        use crate::profile::ProfileKind;
        let s = self.ui();
        let theme = self.theme;
        let ui = FontStyle::new(FontFamily::Ui, (13.0 * s).round(), false);
        let small = FontStyle::new(FontFamily::Ui, (11.5 * s).round(), false);
        let section = FontStyle::new(FontFamily::Ui, (13.0 * s).round(), true);
        let title = FontStyle::new(FontFamily::Ui, (17.0 * s).round(), true);
        let line = s.round().max(1.0);
        let (mx, my) = self.layer_mouse(Owner::Settings);
        let layout = page.profile_layout(area, s)?;
        let (heading, error) = if let Some(editor) = &page.editor {
            (editor.title(), editor.error.as_deref())
        } else if let Some(group) = &page.group_editor {
            (if group.original.is_some() { t("Edit group") } else { t("New group") }.to_owned(), (!group.error.is_empty()).then_some(group.error.as_str()))
        } else {
            return None;
        };
        let frame = layout.frame;
        let radius = (8.0 * s).round();
        g.dl.rect(area, theme.dim);
        g.dl.shadow(Rect::new(frame.x, frame.y + 6.0 * s, frame.w, frame.h), theme.shadow, radius, (18.0 * s).round());
        g.dl.round_rect(frame, theme.overlay, radius);
        g.dl.outline(frame, theme.overlay_border, radius, line);
        let y = baseline(g, layout.title, title);
        g.text(layout.title.x, y, &heading, title, theme.text, layout.title.w);
        if let Some(editor) = &page.editor {
            let labels = editor.tabs.iter().map(|tab| tab.label.as_str());
            self.draw_page_tabs(g, controls, crate::control_motion::Tabs::ProfileEditor, &layout.tabs, (editor.tab, labels), ui);
            for &(i, slot) in &layout.fields {
                let field = &editor.tabs[editor.tab].fields[i];
                if let Some(checked) = field.checked() {
                    let r = Rect::new(slot.x, slot.y + 13.0 * s, 19.0 * s, 19.0 * s).snap();
                    g.dl.round_rect(r, if checked { theme.accent.alpha(0x48) } else { theme.surface }, 4.0 * s);
                    g.dl.outline(r, if i == editor.focus || checked { theme.accent } else { theme.overlay_border }, 4.0 * s, line);
                    let progress = controls.check(editor.tab, i, checked);
                    if progress > 0.0 {
                        let from = g.dl.instances.len();
                        centered(g, r, "✓", ui, theme.text);
                        g.dl.grow(from, progress, (r.x + r.w * 0.5, r.y + r.h * 0.5), 0.6);
                    }
                    let label = Rect::new(r.right() + 9.0 * s, r.y, (slot.right() - r.right() - 9.0 * s).max(0.0), r.h);
                    let y = baseline(g, label, ui);
                    g.text(label.x, y, &field.label, ui, theme.text, label.w);
                    continue;
                }
                if field.is_button() {
                    let r = Rect::new(slot.x, slot.y + 21.0 * s, slot.w, 31.0 * s).snap();
                    g.dl.round_rect(r, if slot.contains(mx, my) { theme.button_hover } else { theme.surface }, 5.0 * s);
                    g.dl.outline(r, if i == editor.focus { theme.accent } else { theme.overlay_border }, 5.0 * s, line);
                    centered(g, r, &field.label, ui, theme.text);
                    continue;
                }
                let control = if field.is_icon() {
                    ProfileFieldControl::Picker
                } else if field.has_dropdown() {
                    ProfileFieldControl::Choice { editable: field.editable, expanded: i == editor.focus && editor.choice.is_some() }
                } else if field.editable {
                    ProfileFieldControl::Text
                } else {
                    ProfileFieldControl::ReadOnly
                };
                let masked = field.masked();
                self.draw_editor_field(g, slot, (&field.label, masked.as_deref().unwrap_or_else(|| field.display())), control, i == editor.focus, (field.editable && masked.is_none()).then_some(Field::Profile(editor.tab, i)));
            }
            if let Some(preview) = layout.scheme_preview {
                let palette = editor.preview_scheme(&self.config).and_then(|name| self.scheme(&name)).unwrap_or(self.palette);
                let rect = Rect::new(preview.x, preview.y + 5.0 * s, preview.w.min(360.0 * s), 36.0 * s).snap();
                self.draw_scheme_swatches(g, rect, small, (color(palette.background), color(palette.foreground), palette.ansi.map(color)));
            }
        } else if let Some(group) = &page.group_editor {
            if let Some(r) = layout.group_defaults {
                let y = baseline(g, r, section);
                g.text(r.x, y, t("Defaults for this group"), section, theme.text, r.w);
            }
            let labels = [t("Name"), t("Parent group"), t("Color"), t("Icon")];
            for &(i, slot) in &layout.fields {
                let focused = i == group.focus;
                if i < 4 {
                    let value = if i == 1 { group.parent_label(&page.groups) } else { &group.fields[i] };
                    let control = if i == 1 { ProfileFieldControl::Choice { editable: false, expanded: focused && group.choice.is_some() } } else { ProfileFieldControl::Text };
                    self.draw_editor_field(g, slot, (labels[i], value), control, focused, (i != 1).then_some(Field::Group(i)));
                } else {
                    let r = slot.inset(0.0, 7.0 * s);
                    g.dl.round_rect(r, if r.contains(mx, my) { theme.button_hover } else { theme.surface }, 5.0 * s);
                    g.dl.outline(r, if focused { theme.accent } else { theme.overlay_border }, 5.0 * s, line);
                    let inner = r.inset(10.0 * s, 0.0);
                    let y = baseline(g, inner, ui);
                    g.text(inner.x, y, ProfileKind::WITH_DEFAULTS[i - 4].label(), ui, theme.text, inner.w - 20.0 * s);
                    g.dl.chevron((inner.right() - 4.0 * s, r.y + r.h * 0.5), 8.0 * s, 0.0, (1.4 * s).max(1.0), theme.text_dim);
                }
            }
        }
        if let Some(r) = layout.thumb {
            g.dl.round_rect(r, theme.overlay_border, r.w * 0.5);
        }
        let list_hint = page.editor.as_ref().and_then(|e| e.tabs[e.tab].fields[e.focus].list_hint());
        let message = page.notice.as_deref().or(error).or(list_hint).unwrap_or_else(|| if page.editor.is_some() { t("Ctrl-Tab switch tab  ·  Tab next field  ·  Ctrl-Enter save") } else { t("Tab next field  ·  Ctrl-Enter save") });
        let y = baseline(g, layout.message, small);
        g.text(layout.message.x, y, message, small, if error.is_some() { Color::rgb(if theme.dark { 0xFF9490 } else { 0xA52320 }) } else if page.notice.is_some() { theme.accent } else { theme.text_dim }, layout.message.w);
        for (r, label, primary) in [(layout.cancel, t("Cancel"), false), (layout.save, t("Save"), true)] {
            g.dl.round_rect(r, if r.contains(mx, my) { theme.button_hover } else if primary { theme.accent.alpha(0x38) } else { theme.surface }, 5.0 * s);
            g.dl.outline(r, if primary { theme.accent } else { theme.overlay_border }, 5.0 * s, line);
            centered(g, r, label, ui, theme.text);
        }
        if let Some((focus, menu)) = page.profile_choice() {
            let (mx, my) = self.layer_mouse(Owner::ProfileChoice);
            let rows = layout.choice_rows(s, focus, menu);
            if let (Some((_, first)), Some((_, last))) = (rows.first(), rows.last()) {
                let panel = Rect::new(first.x, first.y, first.w, last.bottom() - first.y);
                g.dl.shadow(panel, theme.shadow, 0.0, (10.0 * s).round());
                g.dl.rect(panel, theme.surface);
                g.dl.rect(panel, theme.overlay);
                for (index, r) in rows {
                    if index == menu.index || r.contains(mx, my) {
                        g.dl.rect(r, if index == menu.index { theme.accent.alpha(0x42) } else { theme.button_hover });
                    }
                    let inner = r.inset(10.0 * s, 0.0);
                    let y = baseline(g, inner, ui);
                    g.text(inner.x, y, &menu.options[index].1, ui, theme.text, inner.w);
                }
                g.dl.outline(panel, theme.overlay_border, 0.0, line);
            }
        }
        Some(frame)
    }

    fn draw_window_vault<B: TextBackend>(&mut self, g: &mut Gfx<B>, area: Rect) {
        let layer = Layer::Vault;
        let dialog = self.vault_prompt.as_ref();
        let from = self.layers.start(&mut g.dl, layer, dialog.map(|dialog| dialog.opened_at), POP);
        if let Some(dialog) = dialog {
            let (rect, sensitive) = self.draw_vault_dialog(g, area, dialog, false);
            self.layers.pop(&mut g.dl, layer, from, rect, 1, POP);
            if sensitive {
                self.layers.forget_snapshot(layer);
            }
        }
    }

    fn draw_vault_dialog<B: TextBackend>(&self, g: &mut Gfx<B>, area: Rect, dialog: &crate::vault_settings::VaultDialog, unlocked: bool) -> (Rect, bool) {
        let layout = crate::vault_settings::vault_layout(area, self.ui(), dialog, unlocked);
        let frame = layout.frame;
        if dialog.revealed || dialog.value.is_some() {
            g.with_transient_text(|g| self.draw_vault_dialog_content(g, area, dialog, unlocked, layout));
            (frame, true)
        } else {
            self.draw_vault_dialog_content(g, area, dialog, unlocked, layout);
            (frame, false)
        }
    }

    fn draw_vault_dialog_content<B: TextBackend>(&self, g: &mut Gfx<B>, area: Rect, dialog: &crate::vault_settings::VaultDialog, unlocked: bool, layout: crate::vault_settings::VaultLayout) {
        let s = self.ui();
        let theme = self.theme;
        let (mx, my) = self.layer_mouse(if self.vault_prompt.is_some() { Owner::Vault } else { Owner::Settings });
        let frame = layout.frame;
        let radius = (8.0 * s).round();
        let line = s.round().max(1.0);
        let ui = FontStyle::new(FontFamily::Ui, (13.0 * s).round(), false);
        let small = FontStyle::new(FontFamily::Ui, (11.5 * s).round(), false);
        let title = FontStyle::new(FontFamily::Ui, (17.0 * s).round(), true);
        let y = baseline(g, layout.title, title);
        g.dl.rect(area, theme.dim);
        g.dl.shadow(Rect::new(frame.x, frame.y + 6.0 * s, frame.w, frame.h), theme.shadow, radius, (18.0 * s).round());
        g.dl.round_rect(frame, theme.overlay, radius);
        g.dl.outline(frame, theme.overlay_border, radius, line);
        g.dl.set_clip(Some(frame));
        g.text(layout.title.x, y, dialog.kind.title(), title, theme.text, layout.title.w);
        if let Some(entry) = dialog.kind.entry() {
            let r = layout.subtitle;
            let y = baseline(g, r, small);
            g.text(r.x, y, &entry.label, small, theme.text_dim, r.w);
        }
        let menu = dialog.menu(unlocked);
        for (i, &slot) in layout.rows.iter().enumerate().filter(|(_, slot)| slot.h > 0.0) {
            let focused = i == dialog.focus && !dialog.waiting;
            if let Some(label) = menu.get(i) {
                g.dl.round_rect(slot, if slot.contains(mx, my) { theme.button_hover } else { theme.surface }, 5.0 * s);
                g.dl.outline(slot, if focused { theme.accent } else { theme.overlay_border }, 5.0 * s, line);
                let inner = slot.inset(10.0 * s, 0.0);
                let y = baseline(g, inner, ui);
                g.text(inner.x, y, t(label), ui, theme.text, inner.w);
            } else {
                self.draw_editor_field(g, slot, (dialog.field_label(i), &dialog.display(i)), ProfileFieldControl::Text, focused, None);
                if focused { self.text_caret.set(Some(slot)); }
            }
        }
        if let Some(value) = dialog.value.as_deref() {
            let preview = layout.preview;
            g.dl.round_rect(preview, theme.surface, 5.0 * s);
            g.dl.outline(preview, theme.overlay_border, 5.0 * s, line);
            let mut inner = preview.inset(9.0 * s, 5.0 * s);
            inner.w = (inner.w - 5.0 * s).max(0.0);
            let pitch = 19.0 * s;
            let lines = (inner.h / pitch).floor().max(0.0) as usize;
            let mono = FontStyle::new(FontFamily::Mono, (13.0 * s).round(), false);
            let mut wrapped = Vec::new();
            for text in value.split('\n').map(|text| text.trim_end_matches('\r')) {
                if text.is_empty() {
                    wrapped.push(String::new());
                } else {
                    wrapped.extend(wrapped_info(g, text, mono, inner.w));
                }
            }
            let maximum = wrapped.len().saturating_sub(lines);
            dialog.max_scroll.set(maximum);
            let scroll = dialog.scroll.min(maximum);
            g.dl.set_clip(Some(inner));
            for (i, text) in wrapped.iter().skip(scroll).take(lines).enumerate() {
                let r = Rect::new(inner.x, inner.y + i as f32 * pitch, inner.w, pitch);
                let y = baseline(g, r, mono);
                g.text(r.x, y, text, mono, theme.text, r.w);
            }
            g.dl.set_clip(Some(frame));
            if maximum > 0 && lines > 0 {
                let thumb_h = (inner.h * lines as f32 / wrapped.len() as f32).max(10.0 * s).min(inner.h);
                let top = inner.y + (inner.h - thumb_h) * scroll as f32 / maximum as f32;
                g.dl.round_rect(Rect::new(inner.right() + 4.0 * s, top, 3.0 * s, thumb_h), theme.overlay_border, 1.5 * s);
            }
        }
        let status = if dialog.waiting { Some(t("Please wait…")) } else { dialog.issue.map(|issue| issue.message()).or_else(|| dialog.kind.note()) };
        if let Some(status) = status {
            let r = layout.status;
            let y = baseline(g, r, small);
            let ink = if dialog.issue.is_some() { Color::rgb(if theme.dark { 0xFF9490 } else { 0xA52320 }) } else { theme.text_dim };
            g.text(r.x, y, status, small, ink, r.w);
        }
        let end = if dialog.primary().is_none() || dialog.value.is_some() || dialog.waiting && !matches!(dialog.kind, crate::vault_settings::DialogKind::Startup) { t("Close") } else { t("Cancel") };
        let reveal = (dialog.can_reveal() && !dialog.waiting).then(|| if dialog.revealed { t("Hide value") } else { t("Show value") });
        for (r, label, primary) in [(layout.cancel, Some(end), false), (layout.primary, dialog.primary(), true), (layout.reveal, reveal, false)] {
            let Some(label) = label else { continue };
            let enabled = !dialog.waiting || !primary;
            g.dl.round_rect(r, if enabled && r.contains(mx, my) { theme.button_hover } else if primary && enabled { theme.accent.alpha(0x38) } else { theme.surface }, 5.0 * s);
            g.dl.outline(r, if primary && enabled { theme.accent } else { theme.overlay_border }, 5.0 * s, line);
            centered(g, r, label, ui, if enabled { theme.text } else { theme.text_dim });
        }
    }

    fn draw_scheme_editor<B: TextBackend>(&self, g: &mut Gfx<B>, area: Rect, editor: &crate::scheme_editor::SchemeEditor) -> Rect {
        use crate::scheme_editor::{geometry, SchemeEditor};
        let s = self.ui();
        let theme = self.theme;
        let geo = geometry(area, s, editor.scroll);
        let ui = FontStyle::new(FontFamily::Ui, (13.0 * s).round(), false);
        let small = FontStyle::new(FontFamily::Ui, (11.5 * s).round(), false);
        let title = FontStyle::new(FontFamily::Ui, (17.0 * s).round(), true);
        let mono = FontStyle::new(FontFamily::Mono, (13.0 * s).round(), false);
        let radius = (8.0 * s).round();
        let line = s.round().max(1.0);
        let (mx, my) = self.layer_mouse(Owner::Settings);
        g.dl.rect(area, theme.dim);
        g.dl.shadow(geo.frame, theme.shadow, radius, (18.0 * s).round());
        g.dl.round_rect(geo.frame, theme.overlay, radius);
        g.dl.outline(geo.frame, theme.overlay_border, radius, line);
        let text_y = baseline(g, geo.title, title);
        g.text(geo.title.x, text_y, t("Edit color scheme"), title, theme.text, geo.title.w);
        let preview = editor.preview();
        g.dl.set_clip(Some(geo.body));
        for (i, rect) in geo.fields.into_iter().enumerate() {
            if rect.bottom() <= geo.body.y || rect.y >= geo.body.bottom() {
                continue;
            }
            let labeled = Rect::new(rect.x, rect.y, rect.w, (18.0 * s).round());
            let y = baseline(g, labeled, small);
            g.text(labeled.x, y, &SchemeEditor::label(i), small, theme.text_dim, labeled.w);
            let input = Rect::new(rect.x, labeled.bottom(), rect.w, (27.0 * s).round());
            let focused = editor.focus == i;
            g.dl.round_rect(input, theme.surface, 4.0 * s);
            g.dl.outline(input, if focused { theme.accent } else { theme.overlay_border }, 4.0 * s, line);
            let swatch = Rect::new(input.right() - 25.0 * s, input.y + 5.0 * s, 20.0 * s, input.h - 10.0 * s).snap();
            let automatic = editor.automatic(i);
            let sample = if automatic {
                Some(match i {
                    3 => preview.cursor,
                    4 => preview.cursor_text.unwrap_or(preview.background),
                    5 => preview.selection,
                    _ => preview.selection_text.unwrap_or(preview.foreground),
                })
            } else if i > 0 { editor.color(i) } else { None };
            if let Some(c) = sample {
                g.dl.round_rect(swatch, color(c), 3.0 * s);
                g.dl.outline(swatch, theme.overlay_border, 3.0 * s, line);
            }
            let style = if i == 0 { ui } else { mono };
            let x = input.x + 8.0 * s;
            let width = (if i == 0 { input.right() - 6.0 * s } else { swatch.x - 4.0 * s }) - x;
            let y = baseline(g, input, style);
            let value = &editor.fields[i];
            if automatic {
                let label_y = baseline(g, input, small);
                g.text(x, label_y, t("Automatic"), small, theme.text_dim, width.max(0.0));
            }
            if focused && editor.replace {
                let w = g.measure(value, style).min(width).max(0.0);
                g.dl.rect(Rect::new(x, input.y + 3.0 * s, w, input.h - 6.0 * s), theme.selection);
            }
            let text_w = self.field_text(g, Some(Field::Scheme(i)), Rect::new(x, input.y, width.max(0.0), input.h), value, y, style);
            if focused && !editor.replace {
                g.dl.rect(Rect::new(x + text_w.min(width.max(0.0)), input.y + 5.0 * s, line, input.h - 10.0 * s), theme.accent);
            }
        }
        g.dl.set_clip(None);
        if geo.max_scroll > 0.0 && geo.body.h > 0.0 {
            let h = (geo.body.h * geo.body.h / (geo.body.h + geo.max_scroll)).clamp(0.0, geo.body.h);
            let y = geo.body.y + (geo.body.h - h) * (editor.scroll / geo.max_scroll).clamp(0.0, 1.0);
            let thumb = Rect::new(geo.body.right() + 6.0 * s, y, 3.0 * s, h).snap();
            g.dl.round_rect(thumb, theme.overlay_border, 2.0 * s);
        }
        self.draw_palette_sample(g, geo.preview, preview, mono);
        let y = baseline(g, geo.message, small);
        let message = editor.error.map_or_else(|| t("Tab next field  ·  Ctrl-Enter save").to_owned(), |issue| issue.message());
        g.text(geo.message.x, y, &message, small, if editor.error.is_some() { theme.accent } else { theme.text_dim }, geo.message.w);
        for (rect, label, primary) in [(geo.cancel, t("Cancel"), false), (geo.save, t("Save"), true)] {
            g.dl.round_rect(rect, if rect.contains(mx, my) { theme.button_hover } else if primary { theme.accent.alpha(0x38) } else { theme.surface }, 5.0 * s);
            g.dl.outline(rect, if primary { theme.accent } else { theme.overlay_border }, 5.0 * s, line);
            centered(g, rect, label, ui, theme.text);
        }
        geo.frame
    }

    fn draw_palette_sample<B: TextBackend>(&self, g: &mut Gfx<B>, area: Rect, palette: aster_vt::Palette, font: FontStyle) {
        let s = self.ui();
        let inner = area.inset(10.0 * s, 5.0 * s);
        let sample = t("Selected text");
        let step = g.measure("0", font).ceil().max(1.0);
        let line_h = (font.px() + 4.0 * s).ceil();
        let first = Rect::new(inner.x, inner.y, inner.w, line_h);
        let second = Rect::new(inner.x, first.bottom(), inner.w, line_h);
        let third = Rect::new(inner.x, second.bottom(), inner.w, line_h);
        g.dl.round_rect(area, color(palette.background), 5.0 * s);
        g.dl.outline(area, self.theme.overlay_border, 5.0 * s, s.round().max(1.0));
        g.dl.set_clip(Some(inner));
        let y = baseline(g, first, font);
        g.text(first.x, y, t("Terminal color preview"), font, color(palette.foreground), first.w);
        let y = baseline(g, second, font);
        let selected_w = g.measure(sample, font).min(second.w);
        g.dl.rect(Rect::new(second.x, second.y, selected_w, second.h), color(palette.selection));
        g.text(second.x, y, sample, font, color(palette.selection_text.unwrap_or(palette.foreground)), selected_w);
        let cursor = Rect::new(second.x + selected_w + step, second.y + 1.0, step, second.h - 2.0);
        g.dl.rect(cursor, color(palette.cursor));
        g.text(cursor.x, y, "_", font, color(palette.cursor_text.unwrap_or(palette.background)), cursor.w);
        let y = baseline(g, third, font);
        for (i, &c) in palette.ansi.iter().enumerate() {
            let x = third.x + step * (i * 2) as f32;
            g.text(x, y, &format!("{i:X}"), font, color(c), step * 2.0);
        }
        g.dl.set_clip(None);
    }

    fn draw_vault_icon<B: TextBackend>(&self, g: &mut Gfx<B>, x: f32, y: f32, kind: aster_vault::SecretKind) {
        let s = self.ui();
        let ink = self.theme.accent;
        let line = s.round().max(1.0);
        let tile = Rect::new(x, y, 30.0 * s, 30.0 * s).snap();
        g.dl.round_rect(tile, ink.alpha(0x28), 5.0 * s);
        let r = tile.inset(7.0 * s, 7.0 * s);
        match kind {
            aster_vault::SecretKind::KeyFile => {
                g.dl.outline(r.inset(2.0 * s, 0.0), ink, 2.0 * s, line);
                for n in [6.0, 10.0] {
                    g.dl.rect(Rect::new(r.x + 5.0 * s, r.y + n * s, 6.0 * s, line), ink);
                }
            }
            aster_vault::SecretKind::KeyPassphrase => {
                g.dl.outline(Rect::new(r.x, r.y + 4.0 * s, 8.0 * s, 8.0 * s), ink, 4.0 * s, line);
                g.dl.rect(Rect::new(r.x + 8.0 * s, r.y + 8.0 * s, 8.0 * s, line), ink);
                g.dl.rect(Rect::new(r.right() - 3.0 * s, r.y + 8.0 * s, line, 4.0 * s), ink);
            }
            _ => {
                g.dl.outline(Rect::new(r.x + 4.0 * s, r.y, 8.0 * s, 9.0 * s), ink, 3.0 * s, line);
                g.dl.round_rect(Rect::new(r.x + 2.0 * s, r.y + 6.0 * s, 12.0 * s, 10.0 * s), ink, 2.0 * s);
            }
        }
    }

    fn draw_font_sample<B: TextBackend>(&self, g: &mut Gfx<B>, rect: Rect, ui: FontStyle, palette: aster_vt::Palette) {
        let s = self.ui();
        let pad = (12.0 * s).round();
        let inner = rect.inset(pad, (6.0 * s).round());
        let label = Rect::new(inner.x, inner.y, inner.w, (17.0 * s).round());
        let line = Rect::new(inner.x, label.bottom(), inner.w, (inner.bottom() - label.bottom()).max(0.0));
        let radius = (6.0 * s).round();
        g.dl.round_rect(rect, color(palette.background), radius);
        g.dl.outline(rect, self.theme.overlay_border, radius, s.round().max(1.0));
        let y = baseline(g, label, ui);
        g.text(label.x, y, t("Font preview"), ui, color(palette.foreground), label.w);
        let size = self.metrics.map_or(self.config.terminal.font_size * self.scale, |m| m.px);
        let style = FontStyle { ligatures: self.config.terminal.ligatures, ..FontStyle::new(FontFamily::Mono, size.min(line.h).max(1.0), false) };
        let y = baseline(g, line, style);
        g.dl.set_clip(Some(line));
        let regular = format!("{}  -> == !=", t("Aa"));
        let advance = g.text(line.x, y, &regular, style, color(palette.foreground), line.w);
        let x = line.x + advance + pad;
        g.text(x, y, t("Aa"), FontStyle { bold: true, ..style }, color(palette.ansi[4]), (line.right() - x).max(0.0));
        g.dl.set_clip(None);
    }

    fn draw_scheme_swatches<B: TextBackend>(&self, g: &mut Gfx<B>, rect: Rect, font: FontStyle, (bg, fg, colors): (Color, Color, [Color; 16])) {
        let s = self.ui();
        let radius = (6.0 * s).round();
        let pad = (6.0 * s).round();
        g.dl.round_rect(rect, bg, radius);
        g.dl.outline(rect, self.theme.overlay_border, radius, s.round().max(1.0));
        let inner = rect.inset(pad, pad);
        let y = baseline(g, inner, font);
        let sample_w = g.text(inner.x, y, t("Aa"), font, fg, inner.w * 0.25);
        let grid_x = inner.x + sample_w.ceil() + pad;
        let gap = (3.0 * s).min((inner.right() - grid_x).max(0.0) / 16.0);
        let cell_w = ((inner.right() - grid_x - 7.0 * gap) / 8.0).max(0.0);
        let cell_h = (inner.h - gap) / 2.0;
        for (i, color) in colors.into_iter().enumerate() {
            let x = grid_x + (i % 8) as f32 * (cell_w + gap);
            let y = inner.y + (i / 8) as f32 * (cell_h + gap);
            g.dl.round_rect(Rect::new(x, y, cell_w, cell_h).snap(), color, 2.0 * s);
        }
    }

    fn draw_page_tabs<'a, B: TextBackend>(&self, g: &mut Gfx<B>, controls: &mut crate::control_motion::Frame<'_>, bar: crate::control_motion::Tabs, tabs: &[Rect], (selected, labels): (usize, impl IntoIterator<Item = &'a str>), font: FontStyle) {
        use crate::control_motion::Tabs;
        let Some(&target) = tabs.get(selected) else { return };
        let indicator = controls.indicator(bar, target);
        let s = self.ui();
        let radius = if bar == Tabs::ProfileEditor { 5.0 * s } else { (6.0 * s).round() };
        let line = s.round().max(1.0);
        let theme = self.theme;
        let (mx, my) = self.layer_mouse(Owner::Base);
        for &tab in tabs {
            if tab == indicator { continue; }
            let base = if bar == Tabs::ProfileEditor { theme.surface } else { theme.overlay };
            g.dl.round_rect(tab, if tab.contains(mx, my) { theme.button_hover } else { base }, radius);
            if matches!(bar, Tabs::Schemes | Tabs::Extensions | Tabs::Profiles) {
                g.dl.outline(tab, theme.overlay_border, radius, line);
            }
        }
        g.dl.round_rect(indicator, theme.accent.alpha(0x30), radius);
        g.dl.outline(indicator, theme.accent, radius, line);
        for (i, (&tab, label)) in tabs.iter().zip(labels).enumerate() {
            let ink = if i != selected && bar == Tabs::ProfileEditor { theme.text_dim } else { theme.text };
            let tab = if bar == Tabs::Extensions { tab.inset(5.0 * s, 0.0) } else { tab };
            centered(g, tab, label, font, ink);
        }
    }

    fn draw_extensions_page<B: TextBackend>(&self, g: &mut Gfx<B>, area: Rect, page: &crate::settings::SettingsPage, ui: FontStyle, small: FontStyle, controls: &mut crate::control_motion::Frame<'_>) {
        use crate::extensions_page::Target;
        let state = &page.extensions;
        let rows = self.extension_rows(page);
        let layout = state.layout(area, self.ui(), &rows);
        let s = self.ui();
        let theme = self.theme;
        let (mx, my) = self.layer_mouse(Owner::Base);
        let radius = (6.0 * s).round();
        let border = s.round().max(1.0);
        let error = Color::rgb(if theme.dark { 0xFF9490 } else { 0xA52320 });
        let button = |g: &mut Gfx<B>, rect: Rect, label: &str, target: Target, enabled: bool| {
            let fill = if enabled && rect.contains(mx, my) { theme.button_hover } else { theme.overlay };
            let focused = state.focus == Some(target);
            g.dl.round_rect(rect, fill, radius);
            g.dl.outline(rect, if focused { theme.accent } else { theme.overlay_border }, radius, border);
            let inner = rect.inset(5.0 * s, 0.0);
            centered(g, inner, label, ui, if enabled { theme.text } else { theme.text_dim });
        };
        g.dl.set_clip(Some(area));
        self.draw_page_tabs(g, controls, crate::control_motion::Tabs::Extensions, &layout.tabs, (usize::from(state.available), [t("Installed"), t("Available")]), ui);
        if let Some(Target::Tab(tab)) = state.focus.filter(|target| *target != Target::Tab(state.available)) {
            g.dl.outline(layout.tabs[usize::from(tab)], theme.accent, radius, border);
        }
        let field_label = if state.available { t("Extension index URL") } else { t("ZIP archive path") };
        self.draw_editor_field(g, layout.field, (field_label, &state.input), ProfileFieldControl::Text, state.editing, Some(Field::Extension));
        let submit_label = if state.available { t("Save") } else { t("Install from file…") };
        button(g, layout.submit, submit_label, Target::Submit, !state.busy && (state.available || !state.input.trim().is_empty()));
        if let Some(rect) = layout.root {
            button(g, rect, t("Open extensions folder"), Target::Root, !state.busy);
        }
        if let Some(text) = state.feedback.as_deref().or_else(|| state.busy.then(|| t("Please wait…"))) {
            let y = baseline(g, layout.feedback, small);
            g.text(layout.feedback.x, y, text, small, theme.text_dim, layout.feedback.w);
        }
        g.dl.set_clip(Some(layout.list));
        if rows.is_empty() {
            let text = state.empty_message(!self.config.extensions.index_url.trim().is_empty());
            let message = Rect::new(layout.list.x, layout.list.y + 12.0 * s, layout.list.w, 27.0 * s);
            let y = baseline(g, message, ui);
            g.text(message.x, y, &text, ui, theme.text_dim, message.w);
        }
        let name_font = FontStyle { bold: true, ..ui };
        for (n, (rect, buttons)) in layout.rows.iter().enumerate() {
            let i = layout.first + n;
            let row = rows.row(i);
            if rect.bottom() <= layout.list.y || rect.y >= layout.list.bottom() { continue; }
            g.dl.round_rect(*rect, theme.overlay, radius);
            g.dl.outline(*rect, theme.overlay_border, radius, border);
            let inner = rect.inset(12.0 * s, 7.0 * s);
            let lines = [(&row.title, name_font, theme.text), (&row.metadata, small, theme.text_dim),
                (&row.description, small, if row.failed && row.status.is_empty() { error } else { theme.text_dim }),
                (&row.status, small, if row.failed { error } else { theme.text_dim })];
            for (j, (text, font, ink)) in lines.into_iter().enumerate() {
                let line = Rect::new(inner.x, inner.y + j as f32 * 19.0 * s, inner.w, 19.0 * s);
                let y = baseline(g, line, font);
                g.text(line.x, y, text, font, ink, line.w);
            }
            for (j, (rect, control)) in buttons.iter().zip(row.buttons.iter()).enumerate() {
                button(g, *rect, &control.label, Target::Row(i, j), control.enabled);
            }
        }
        if let Some(bar) = layout.scrollbar {
            self.draw_settings_scrollbar(&mut g.dl, bar, page.extensions.scroll);
        }
        g.dl.set_clip(None);
    }

    fn draw_scheme_bar<B: TextBackend>(&self, g: &mut Gfx<B>, page: &crate::settings::SettingsPage, bar: crate::settings_colors::SchemeBar, ui: FontStyle, controls: &mut crate::control_motion::Frame<'_>) {
        use crate::settings_colors::SchemeTab;
        let s = self.ui();
        let theme = self.theme;
        let radius = (6.0 * s).round();
        let line = (1.0 * s).round().max(1.0);
        let (mx, my) = self.layer_mouse(Owner::Base);
        let name = page.scheme_tab.name(&self.config.appearance);
        let scheme = page.scheme_item(&page.effective_scheme).and_then(|item| page.scheme_at(item));
        let pending = page.deleting_scheme.as_deref();
        self.draw_page_tabs(g, controls, crate::control_motion::Tabs::Schemes, &bar.tabs, (usize::from(page.scheme_tab == SchemeTab::Light), SchemeTab::ALL.map(SchemeTab::label)), ui);
        let mut current = bar.current;
        let caption = if let Some(name) = pending {
            let count = crate::settings_colors::removed_rules(&self.config, name);
            if count == 0 { tf("Delete the color scheme {name}?", &[("name", name)]) }
            else { tf("Delete {count} tab rules and scheme {name}?", &[("count", &count.to_string()), ("name", name)]) }
        } else {
            let right = if scheme.is_some_and(|row| row.custom) { bar.cancel.x } else if scheme.is_some() { bar.delete.x } else { bar.delete.right() };
            current.w = (right - current.x).max(0.0);
            if name.eq_ignore_ascii_case(&page.effective_scheme) {
                tf("Current color scheme: {name}", &[("name", &page.effective_scheme)])
            } else {
                tf("{name} is not available, using {effective}", &[("name", name), ("effective", &page.effective_scheme)])
            }
        };
        let y = baseline(g, current, ui);
        g.text(current.x, y, &caption, ui, theme.text, current.w);
        let custom = scheme.is_some_and(|row| row.custom);
        let edit = if custom { bar.cancel } else { bar.delete };
        for (visible, rect, label) in [
            (scheme.is_some() && pending.is_none(), edit, t("Edit")),
            (pending.is_some(), bar.cancel, t("Cancel")),
            (custom || pending.is_some(), bar.delete, t("Delete scheme")),
        ] {
            if visible {
                g.dl.round_rect(rect, if rect.contains(mx, my) { theme.button_hover } else { theme.overlay }, radius);
                g.dl.outline(rect, theme.overlay_border, radius, line);
                centered(g, rect, label, ui, theme.text);
            }
        }
    }

    fn draw_sync_row<B: TextBackend>(&self, g: &mut Gfx<B>, page: &crate::settings::SettingsPage, geometry: crate::settings::Row, row: crate::sync_settings::Row, ui: FontStyle, small: FontStyle) {
        use crate::sync_settings::{button_rects, Button, Row};
        let s = self.ui();
        let selected = geometry.kind == crate::settings::RowKind::Item(page.selected);
        let editing = row == Row::New && selected && page.editing_current();
        let confirming = page.sync.confirming(row);
        let (label, detail) = page.sync.labels(row);
        let detail = if editing { page.notice.as_deref().unwrap_or(&detail) } else { &detail };
        let x = geometry.rect.x + (14.0 * s).round();
        let width = if row.stacked(geometry.rect.w, s) { geometry.rect.w - 28.0 * s } else { geometry.control.x - x - 12.0 * s };
        g.text(x, geometry.rect.y + (25.0 * s).round(), &label, ui, self.theme.text, width.max(1.0));
        g.text(x, geometry.rect.y + (43.0 * s).round(), detail, small, if confirming || editing && page.notice.is_some() { self.theme.accent } else { self.theme.text_dim }, width.max(1.0));
        let buttons = row.buttons(confirming, editing);
        let rects = button_rects(geometry.control, s, buttons.len(), editing);
        let radius = (6.0 * s).round();
        let line = s.round().max(1.0);
        if editing {
            let c = geometry.control;
            let field = Rect::new(c.x, c.y, (rects[0].x - c.x - 5.0 * s).max(1.0), c.h);
            g.dl.round_rect(field, self.theme.overlay, radius);
            g.dl.outline(field, self.theme.accent, radius, line);
            let inner = field.inset(8.0 * s, 0.0);
            let y = baseline(g, inner, ui);
            let text = page.edit_text();
            if text.is_empty() && self.preedit.is_empty() { g.text(inner.x, y, t("Config name"), ui, self.theme.text_dim, inner.w); }
            let width = self.field_text(g, page.shown.get(page.selected).copied().map(Field::Setting), inner, text, y, ui);
            g.dl.rect(Rect::new(inner.x + width, field.y + 7.0 * s, line, field.h - 14.0 * s), self.theme.accent);
        }
        for (index, (&button, rect)) in buttons.iter().zip(rects).enumerate() {
            let enabled = button == Button::Cancel || self.sync_view.status != crate::sync::Status::Syncing && (!self.config.read_only() || button == Button::Refresh);
            let focused = selected && !editing && index == if confirming { 0 } else { page.sync.action.min(buttons.len() - 1) };
            let hover = enabled && rect.contains(self.layer_mouse(Owner::Base).0, self.layer_mouse(Owner::Base).1);
            g.dl.round_rect(rect, if hover { self.theme.button_hover } else { self.theme.overlay }, radius);
            g.dl.outline(rect, if focused { self.theme.accent } else { self.theme.overlay_border }, radius, line);
            centered(g, rect.inset(3.0 * s, 0.0), button.label(), ui, if enabled { self.theme.text } else { self.theme.text_dim });
        }
    }

    fn setting_detail<'a>(&self, page: &'a crate::settings::SettingsPage, setting: &crate::settings::Setting, selected: bool) -> (&'a str, bool) {
        let notice = if setting.key == "appearance.background-image" && self.background.failed {
            Some(t("Could not load the background image"))
        } else if selected && setting.key == "vault.remember-minutes" {
            page.vault_notice()
        } else if selected {
            page.notice.as_deref()
        } else {
            None
        };
        notice.map_or_else(|| (t(setting.hint), false), |notice| (notice, true))
    }

    fn shortcut_layout<B: TextBackend>(&self, g: &mut Gfx<B>, small: FontStyle, size: (f32, f32), n: usize) -> Option<crate::settings::ShortcutLayout> {
        let (width, s) = size;
        let page = self.settings.as_ref()?;
        let action = page.shortcut(page.shown[n])?;
        #[cfg(test)]
        crate::settings::record_list_work(0, 1);
        let mut bindings: Vec<_> = self.keymap.bindings_of(&action).map(crate::keymap::format_binding).collect();
        let capturing = page.capture.as_ref().is_some_and(|capture| capture.action == action);
        if let Some(capture) = page.capture.as_ref().filter(|c| c.action == action) {
            bindings = vec![if capture.chords.is_empty() { t("Press a key, click, scroll or release modifiers").to_owned() } else { crate::keymap::format_binding(&capture.chords) }];
        } else if bindings.is_empty() {
            bindings.push(t("None").to_owned());
        }
        let hint = if capturing {
            format!("{} · {}", action.id(), t("Press the new shortcut"))
        } else if n == page.selected {
            format!("{} · {}", action.id(), page.notice.as_deref().unwrap_or_else(|| t("Enter replace  ·  Insert add  ·  Del clear  ·  Shift-Del restore defaults")))
        } else {
            action.id()
        };
        let mut layout = crate::settings::ShortcutLayout::new(width, s, bindings, &hint, |text| g.measure(text, small));
        layout.id_width = g.measure(&action.id(), small);
        Some(layout)
    }

    fn measure_settings<B: TextBackend>(&mut self, g: &mut Gfx<B>, small: FontStyle, measured: crate::settings::Measurements) {
        use crate::settings::{Control, SETTINGS};
        let Some(page) = self.settings.as_ref() else { return };
        if let Some(old) = page.shortcut_changes(&measured) {
            if old != measured.selected {
                let layout = self.shortcut_layout(g, small, measured.size, old).unwrap();
                self.settings.as_mut().unwrap().replace_shortcut(old, layout);
            }
            let layout = self.shortcut_layout(g, small, measured.size, measured.selected).unwrap();
            let page = self.settings.as_mut().unwrap();
            page.replace_shortcut(measured.selected, layout);
            page.measured = Some(measured);
            return;
        }
        let (width, s) = measured.size;
        let info_rows = measured.info.iter().map(|(index, text)| {
            let inset = if SETTINGS[*index].key == "info.sync-status" { 15.0 } else { 0.0 };
            (*index, wrapped_info(g, text, small, (crate::settings::card_text_width(None, width, s) - inset * s).max(1.0)))
        }).collect();
        let ui = FontStyle::new(FontFamily::Ui, (14.0 * s).round(), false);
        let vault_control = (crate::settings::CONTROL_WIDTH * s).min(width * 0.45).round();
        let vault_width = (width - (crate::settings::CARD_TEXT + crate::settings::CARD_PAD + 24.0) * s - vault_control).max(40.0 * s);
        let vault_rows: Vec<_> = page.shown.iter().enumerate().filter_map(|(n, &index)| {
            let row = page.vault_at(index)?;
            let (label, hint) = row.labels(&page.vault);
            Some((index, label, (n == page.selected).then(|| page.vault_notice()).flatten().unwrap_or(hint),
                if matches!(row, crate::settings::VaultRow::Entry(_)) { vault_width - 4.0 * s } else { vault_width }))
        }).collect();
        let mut name_rows: std::collections::BTreeMap<_, _> = page.shown.iter().filter_map(|&index| {
            let setting = SETTINGS.get(index)?;
            let control = (!matches!(setting.control, Control::ReadOnly(_))).then_some(setting.control);
            Some((index, wrapped_info(g, t(setting.label), ui, crate::settings::card_text_width(control, width, s))))
        }).collect();
        name_rows.extend(vault_rows.iter().map(|&(index, label, _, width)| (index, wrapped_info(g, label, ui, width))));
        let mut hint_rows: std::collections::BTreeMap<_, _> = page.shown.iter().enumerate().filter_map(|(n, &index)| {
            let setting = SETTINGS.get(index).filter(|setting| !matches!(setting.control, Control::ReadOnly(_)))?;
            let (detail, _) = self.setting_detail(page, setting, n == page.selected);
            Some((index, wrapped_info(g, detail, small, crate::settings::card_text_width(Some(setting.control), width, s))))
        }).collect();
        hint_rows.extend(vault_rows.iter().filter(|row| !row.2.is_empty()).map(|&(index, _, detail, width)| (index, wrapped_info(g, detail, small, width))));
        let shortcuts = page.shown.iter().enumerate().filter_map(|(n, &index)| {
            self.shortcut_layout(g, small, measured.size, n).map(|layout| (index, layout))
        }).collect();
        let Some(page) = self.settings.as_mut() else { return };
        page.info_rows = info_rows;
        page.hint_rows = hint_rows;
        page.name_rows = name_rows;
        page.shortcut_rows = shortcuts;
        page.update_measurements(measured);
    }

    fn draw_settings<B: TextBackend>(&mut self, g: &mut Gfx<B>, now: Instant, controls: &mut crate::control_motion::Frame<'_>) {
        use crate::settings::{Control, RowKind, VaultRow, SETTINGS, CARD_PAD, CARD_TEXT, HINT_LINE, NAME_LINE};
        let s = self.ui();
        let ui = FontStyle::new(FontFamily::Ui, (14.0 * s).round(), false);
        let small = FontStyle::new(FontFamily::Ui, (12.0 * s).round(), false);
        let icons = FontStyle::new(FontFamily::Icons, (20.0 * s).round(), false);
        let link_icon = FontStyle::new(FontFamily::Icons, (12.0 * s).round(), false);
        let (_, _, width) = crate::settings::column_widths(self.chrome.content, s);
        let Some(page) = self.settings.as_ref() else {
            self.layers.start(&mut g.dl, Layer::RestartNotice, None, TOAST_OUT);
            self.hover_state.settings = Default::default();
            self.setting_tip = Default::default();
            return;
        };
        let info = if let Some(previous) = &page.measured {
            previous.info.iter().map(|(index, _)| (*index, self.setting_text(&SETTINGS[*index]))).collect()
        } else {
            page.shown.iter().filter_map(|&index| {
                let setting = SETTINGS.get(index).filter(|setting| matches!(setting.control, Control::ReadOnly(_)))?;
                Some((index, self.setting_text(setting)))
            }).collect()
        };
        let notice = page.vault_notice();
        let selected = if notice.is_some() || page.capture.is_some() || page.shown.get(page.selected).and_then(|&i| page.shortcut(i)).is_some() { page.selected } else { usize::MAX };
        let measured = crate::settings::Measurements {
            size: (width, s), language: crate::i18n::language(), font: self.config.appearance.ui_font.clone(),
            atlas: g.atlas_generation(), selected, notice: notice.map(str::to_owned),
            capture: page.capture.clone(), background_failed: self.background.failed, info,
        };
        if page.measured.as_ref() != Some(&measured) {
            self.measure_settings(g, small, measured);
        }
        let Some(mut geo) = self.settings_viewport(now) else { return };
        let animate = self.animations();
        self.settings.as_mut().unwrap().scroll = geo.scroll;
        let page = self.settings.as_ref().unwrap();
        let scroll = self.list_motion.settings.sample(geo.scroll, (geo.height - geo.list.h).max(0.0), animate && !page.editing() && page.choice_menu.is_none(), now, &mut self.motion);
        let theme = self.theme;
        let line = (1.0 * s).round().max(1.0);
        let (mx, my) = self.layer_mouse(Owner::Base);
        g.dl.rect(geo.page, theme.surface);
        let title = FontStyle::new(FontFamily::Ui, (27.0 * s).round(), true);
        let section = FontStyle::new(FontFamily::Ui, (15.0 * s).round(), true);
        let control_radius = (4.0 * s).round();
        if let Some(r) = geo.page_menu {
            let open = self.menu.as_ref().is_some_and(crate::menu::Menu::lists_pages);
            control_box(g, r, theme, s, r.contains(mx, my), open);
            g.dl.chevron((r.right() - 14.0 * s, r.y + r.h / 2.0), 9.0 * s, if open { 270.0 } else { 90.0 }, 1.4 * s, theme.text_dim);
            let label = if page.searching() { t("Settings") } else { t(crate::settings::PAGES[page.page]) };
            let y = baseline(g, r, ui);
            g.text(r.x + 10.0 * s, y, label, ui, theme.text, (r.w - 38.0 * s).max(0.0));
        } else {
            let ty = baseline(g, geo.title, title);
            g.text(geo.title.x, ty, t("Settings"), title, theme.text, geo.title.w);
        }
        let radius = (6.0 * s).round();
        let mut shortcut_tip = None;
        if let Some(r) = geo.show_hidden {
            let checked = page.show_hidden_profiles;
            g.dl.round_rect(r, if r.contains(mx, my) { theme.button_hover } else { theme.overlay }, radius);
            g.dl.outline(r, if checked { theme.accent } else { theme.overlay_border }, radius, line);
            let mark = Rect::new(r.x + 8.0 * s, r.y + (r.h - 16.0 * s) * 0.5, 16.0 * s, 16.0 * s);
            g.dl.outline(mark, if checked { theme.accent } else { theme.text_dim }, 3.0 * s, line);
            if checked { g.dl.check(mark.inset(2.0 * s, 2.0 * s), theme.accent); }
            let y = baseline(g, r, ui);
            g.text(mark.right() + 6.0 * s, y, t("Show hidden"), ui, theme.text, (r.right() - mark.right() - 10.0 * s).max(0.0));
        }
        let extension_search = page.extensions_page() && page.extensions.available;
        let caret_h = (16.0 * s).round();
        if !page.extensions_page() || extension_search {
            g.dl.round_rect(geo.field, theme.overlay, radius);
            let editing = page.editing() || page.focus_visible || page.extensions.editing || self.config_editor_focused();
            g.dl.outline(geo.field, if editing { theme.overlay_border } else { theme.accent }, radius, line);
            let mut field_text = geo.field.inset((10.0 * s).round(), 0.0);
            let visible = !page.query.is_empty();
            let fade = controls.clear_query(visible);
            if visible { field_text.w = (geo.clear.x - field_text.x - 4.0 * s).max(0.0); }
            if fade > 0.0 {
                let from = g.dl.instances.len();
                if visible && geo.clear.contains(mx, my) { g.dl.round_rect(geo.clear, theme.button_hover, radius); }
                centered(g, geo.clear, G_CLOSE, FontStyle::new(FontFamily::Icons, (10.0 * s).round(), false), theme.text);
                g.dl.pop_in(from, fade, (geo.clear.x + geo.clear.w * 0.5, geo.clear.y + geo.clear.h * 0.5));
            }
            let fy = baseline(g, field_text, ui);
            if page.query.is_empty() && self.preedit.is_empty() {
                let prompt = if extension_search { t("Search extensions") } else if page.colors_page() { t("Search color schemes") } else if page.searching_vault() { t("Search secrets") } else { t("Search settings") };
                g.text(field_text.x, fy, prompt, ui, theme.text_dim, field_text.w);
            }
            let qw = self.field_text(g, Some(Field::SettingsQuery(page.page)), field_text, &page.query, fy, ui);
            if !editing {
                g.dl.rect(Rect::new(field_text.x + qw + 1.0, geo.field.y + ((geo.field.h - caret_h) / 2.0).round(), line, caret_h), theme.accent);
            }
        }
        for (k, r) in geo.pages.iter().enumerate() {
            let current = !page.searching() && page.page == k;
            if current {
                g.dl.round_rect(*r, theme.accent.alpha(0x30), radius);
                g.dl.round_rect(Rect::new(r.x, r.y + (8.0 * s).round(), (3.0 * s).round(), (r.h - (16.0 * s).round()).max(line)), theme.accent, (1.5 * s).round());
            } else if r.contains(mx, my) {
                g.dl.round_rect(*r, theme.button_hover, radius);
            }
            let inner = r.inset((14.0 * s).round(), 0.0);
            let y = baseline(g, inner, ui);
            g.text(inner.x, y, t(crate::settings::PAGES[k]), ui, if current { theme.text } else { theme.text_dim }, inner.w);
        }
        if let Some(bar) = geo.scheme_bar {
            self.draw_scheme_bar(g, page, bar, ui, controls);
        }
        if let Some(sample) = geo.font_sample {
            let palette = if page.colors_page() { self.scheme(&page.effective_scheme).unwrap_or(self.palette) } else { self.palette };
            self.draw_font_sample(g, sample, small, palette);
        }
        let layer = Layer::RestartNotice;
        let from = self.layers.start(&mut g.dl, layer, self.layers.opened(layer, geo.restart.is_some()), TOAST_OUT);
        if let Some(button) = geo.restart {
            g.dl.round_rect(button, if button.contains(mx, my) { theme.button_hover } else { theme.overlay }, radius);
            g.dl.outline(button, theme.accent, radius, if page.selected == page.shown.len() { 2.0 * line } else { line });
            centered(g, button, t("Restart to apply"), ui, theme.text);
            self.layers.pop(&mut g.dl, layer, from, button, 0, TOAST_IN);
        }
        if page.extensions_page() {
            self.setting_tip = Default::default();
            self.draw_extensions_page(g, geo.list, page, ui, small, controls);
            return;
        }
        if let Some(tabs) = geo.profile_tabs {
            self.draw_page_tabs(g, controls, crate::control_motion::Tabs::Profiles, &tabs, (usize::from(page.profiles_advanced), [t("Profiles"), t("Advanced")]), ui);
        }
        if self.config_editor_layout().is_some() {
            self.setting_tip = Default::default();
            self.draw_config_editor(g, geo.list);
            return;
        }
        if page.shown.is_empty() {
            let message = if page.colors_page() { t("No color schemes match") } else if page.searching_vault() { t("No secrets match") } else { t("No settings match") };
            centered(g, Rect::new(geo.list.x, geo.list.y, geo.list.w, (80.0 * s).round()), message, ui, theme.text_dim);
        }
        let inset = (2.0 * s).round();
        self.motion |= geo.present_rows(page, scroll, now, animate);
        let hot = geo.rows.iter().rev().find_map(|row| match row.kind {
            RowKind::Item(n) if geo.list.contains(mx, my) && row.rect.inset(0.0, inset).contains(mx, my) => Some(page.shown[n]),
            _ => None,
        });
        let animate = self.animations();
        self.motion |= self.hover_state.settings.aim(hot, animate, now);
        let details = self.setting_tip.track(if page.editing() || (scroll - geo.scroll).abs() > 0.5 { None } else { hot }, now);
        g.dl.set_clip(Some(geo.list));
        let current_scheme = page.scheme_item(if page.colors_page() { &page.effective_scheme } else { self.current_scheme() });
        let (mx, my) = if geo.list.contains(mx, my) { (mx, my) } else { (-1.0, -1.0) };
        if let Some(about) = geo.about {
            if about.bottom() >= geo.list.y && about.y <= geo.list.bottom() {
                g.dl.round_rect(about, theme.overlay, radius);
                let icon_size = (64.0 * s).round();
                let icon = Rect::new(about.x + ((about.w - icon_size) / 2.0).round(), about.y + (12.0 * s).round(), icon_size, icon_size);
                g.image(crate::settings::APPLICATION_ICON, icon);
                let name = Rect::new(about.x, about.y + (78.0 * s).round(), about.w, (29.0 * s).round());
                centered(g, name, "Aster", title, theme.text);
                let version = if self.installation == crate::installation::State::Installed {
                    tf("Version {version} · Installed", &[("version", crate::update::CURRENT)])
                } else {
                    tf("Version {version}", &[("version", crate::update::CURRENT)])
                };
                let version_line = Rect::new(about.x, name.bottom(), about.w, (18.0 * s).round());
                centered(g, version_line, &version, ui, theme.text_dim);
            }
        }
        let mut values = crate::settings::ConfigValues::new(&self.config);
        values.display = Some(std::mem::take(&mut self.settings_display));
        for &row in &geo.rows {
            if row.rect.bottom() < geo.list.y || row.rect.y > geo.list.bottom() {
                continue;
            }
            match row.kind {
                RowKind::Section(name) => {
                    let h = (22.0 * s).round();
                    let r = Rect::new(row.rect.x + (2.0 * s).round(), row.rect.bottom() - h - (6.0 * s).round(), (row.rect.w - 4.0 * s).max(0.0), h);
                    let y = baseline(g, r, section);
                    g.text(r.x, y, t(name), section, theme.text, r.w);
                }
                RowKind::Item(n) => {
                    let selected = n == page.selected;
                    let item = page.shown[n];
                    let focused = selected && page.focus_visible;
                    let pressed = self.drag == Drag::SettingsCard(item) && hot == Some(item);
                    if geo.about.is_some() && n < crate::settings::APPLICATION_ACTIONS.len() {
                        let card = row.rect;
                        let hover = (hot == Some(item)).then_some(theme.button_hover);
                        setting_card(g, card, theme, s, hover, pressed, focused);
                        if n == 0 {
                            centered(g, card, self.application_update_label(), ui, theme.text);
                        } else {
                            let icon_box = Rect::new(card.x + (CARD_PAD * s).round(), card.y, (20.0 * s).round(), card.h);
                            let setting = &SETTINGS[item];
                            centered(g, icon_box, crate::settings::setting_icon(setting), icons, theme.text);
                            let link = Rect::new(card.right() - (CARD_PAD * s).round() - (16.0 * s).round(), card.y, (16.0 * s).round(), card.h);
                            if setting.control.external() {
                                centered(g, link, "\u{E8A7}", link_icon, theme.text_dim);
                            }
                            let tx = card.x + (CARD_TEXT * s).round();
                            let w = (link.x - tx - 8.0 * s).max(0.0);
                            let top = card.y + ((card.h - (NAME_LINE + HINT_LINE) * s) / 2.0).round();
                            let name = Rect::new(tx, top, w, (NAME_LINE * s).round());
                            let y = baseline(g, name, ui);
                            g.text(tx, y, t(setting.label), ui, theme.text, w);
                            let hint = Rect::new(tx, name.bottom(), w, (HINT_LINE * s).round());
                            let y = baseline(g, hint, small);
                            g.text(tx, y, t(setting.hint), small, theme.text_dim, w);
                        }
                        continue;
                    }
                    let card = row.rect.inset(0.0, inset);
                    if page.tree_at(item).is_some() {
                        if selected {
                            g.dl.round_rect(card, theme.accent.alpha(0x26), radius);
                        } else if let Some(fill) = hover_fill(&self.hover_state.settings, item, now, theme.button_hover) {
                            g.dl.round_rect(card, fill, radius);
                        }
                    } else {
                        setting_card(g, card, theme, s, hover_fill(&self.hover_state.settings, item, now, theme.button_hover), pressed, focused);
                    }
                    if let Some(action) = page.shortcut(item) {
                        let tx = row.rect.x + (14.0 * s).round();
                        let layout = &page.shortcut_rows[&item];
                        let capturing = page.capture.as_ref().is_some_and(|capture| capture.action == action);
                        g.text(tx, row.rect.y + (24.0 * s).round(), &action.label_for(page.shortcut_name(item)), ui, theme.text, layout.label_width);
                        let mut bindings = self.keymap.bindings_of(&action);
                        for (lines, local) in &layout.chips {
                            let binding = if capturing { None } else { bindings.next() };
                            let conflict = binding.and_then(|b| self.keymap.actions_for_binding(b).find(|a| *a != &action));
                            let c = Rect::new(row.rect.x + local.x, row.rect.y + local.y, local.w, local.h);
                            g.dl.round_rect(c, theme.button_hover, control_radius);
                            let ink = if conflict.is_some() { Color::rgb(if theme.dark { 0xFF9490 } else { 0xA52320 }) } else { theme.text };
                            g.dl.outline(c, if conflict.is_some() { ink } else if capturing { theme.accent } else { theme.overlay_border }, control_radius, line);
                            let remove = if binding.is_some() { 18.0 * s } else { 0.0 };
                            if remove > 0.0 {
                                centered(g, Rect::new(c.right() - remove, c.y, remove, c.h), "×", small, theme.text_dim);
                            }
                            if let Some(other) = conflict.filter(|_| c.contains(mx, my) && geo.list.contains(mx, my)) {
                                shortcut_tip = Some(crate::i18n::tf("Also bound to {action}", &[("action", &other.label())]));
                            }
                            for (k, text) in lines.iter().enumerate() {
                                let line = Rect::new(c.x, c.y + (3.0 + 16.0 * k as f32) * s, c.w - remove, 16.0 * s);
                                centered(g, line, text, small, if capturing { theme.text_dim } else { ink });
                            }
                        }
                        let ink = if selected && page.notice.is_some() { theme.accent } else { theme.text_dim };
                        for (k, hint) in layout.hint_lines.iter().enumerate() {
                            let r = Rect::new(tx, row.rect.y + layout.hint_top + k as f32 * 16.0 * s, layout.label_width, 16.0 * s);
                            let y = baseline(g, r, small);
                            g.text(r.x, y, hint, small, ink, r.w);
                        }
                        continue;
                    }
                    if let Some(sync_row) = page.sync_row(item) {
                        self.draw_sync_row(g, page, row, sync_row, ui, small);
                        continue;
                    }
                    if let Some(vault_row) = page.vault_at(item) {
                        let (_, hint) = vault_row.labels(&page.vault);
                        let mut tx = card.x + (CARD_TEXT * s).round();
                        let c = row.control;
                        if let VaultRow::Entry(i) = vault_row {
                            tx = card.x + (CARD_PAD * s).round();
                            self.draw_vault_icon(g, tx, row.rect.y + (row.rect.h - 30.0 * s) * 0.5, page.vault.entries[i].kind);
                            tx += (40.0 * s).round();
                        } else {
                            centered(g, Rect::new(card.x + (CARD_PAD * s).round(), card.y, (20.0 * s).round(), card.h), "\u{E72E}", icons, theme.text);
                        }
                        let tw = (c.x - tx - 24.0 * s).max(0.0);
                        let notice = selected.then(|| page.vault_notice()).flatten();
                        let detail = notice.unwrap_or(hint);
                        let lines = if detail.is_empty() { &[][..] } else { card_lines(&page.hint_rows, item) };
                        let bottom = card_title(g, card, s, (tx, tw), (card_lines(&page.name_rows, item), lines.len()), ui, theme.text);
                        for (k, text) in lines.iter().enumerate() {
                            let r = Rect::new(tx, bottom + k as f32 * (HINT_LINE * s).round(), tw, (HINT_LINE * s).round());
                            let y = baseline(g, r, small);
                            g.text(tx, y, text, small, if notice.is_some() { theme.accent } else { theme.text_dim }, tw);
                        }
                        let button = match vault_row {
                            VaultRow::Create => t("Set password"),
                            VaultRow::Unlock => t("Unlock"),
                            VaultRow::Manage | VaultRow::Entry(_) => t("Actions…"),
                            VaultRow::Import => t("Import"),
                        };
                        control_box(g, c, theme, s, c.contains(mx, my), false);
                        centered(g, c, button, ui, theme.text);
                        continue;
                    }
                    if let Some(scheme) = page.scheme_at(item) {
                        let c = row.control;
                        let tx = row.rect.x + (CARD_PAD * s).round();
                        let tw = (c.x - tx - 24.0 * s).max(0.0);
                        let marked = current_scheme == Some(item);
                        let detail = !page.colors_page() || marked || scheme.source.is_some() || scheme.custom;
                        let top = card.y + ((card.h - (NAME_LINE + if detail { HINT_LINE } else { 0.0 }) * s) / 2.0).round();
                        let name = Rect::new(tx, top, tw, (NAME_LINE * s).round());
                        let y = baseline(g, name, ui);
                        g.text(tx, y, &scheme.name, ui, theme.text, tw);
                        let detail_y = baseline(g, Rect::new(tx, name.bottom(), tw, (HINT_LINE * s).round()), small);
                        if page.colors_page() {
                            if marked {
                                g.dl.check(Rect::new(tx, name.bottom() + ((HINT_LINE - 14.0) * s / 2.0).round(), 14.0 * s, 14.0 * s), theme.accent);
                            }
                            if let Some(source) = scheme.source.as_deref().or_else(|| scheme.custom.then(|| t("Custom scheme"))) {
                                let offset = if marked { 20.0 * s } else { 0.0 };
                                g.text(tx + offset, detail_y, source, small, theme.text_dim, (tw - offset).max(0.0));
                            }
                        } else {
                            let mut detail = scheme.source.as_deref().unwrap_or_else(|| if scheme.custom { t("Custom") } else { t("Built-in") }).to_owned();
                            if marked {
                                detail.push_str(" · ");
                                detail.push_str(t("Current"));
                            }
                            g.text(tx, detail_y, &detail, small, theme.text_dim, tw);
                        }
                        self.draw_scheme_swatches(g, c, small, (Color::rgb(scheme.background), Color::rgb(scheme.foreground), scheme.colors.map(Color::rgb)));
                        continue;
                    }
                    if let Some(tree) = page.tree_at(item) {
                        self.draw_profile_tree_row(g, page, tree, row.rect, (selected, (mx, my)), controls);
                        continue;
                    }
                    let setting = &SETTINGS[item];
                    let enabled = self.setting_enabled(setting);
                    let ink = if enabled { theme.text } else { theme.text_dim.alpha(0x80) };
                    let icon_box = Rect::new(card.x + (CARD_PAD * s).round(), card.y, (20.0 * s).round(), card.h);
                    centered(g, icon_box, crate::settings::setting_icon(setting), icons, ink);
                    let tx = card.x + (CARD_TEXT * s).round();
                    let read_only = matches!(setting.control, Control::ReadOnly(_));
                    let tw = if read_only { (card.right() - tx - CARD_PAD * s).max(1.0) } else { (row.control.x - tx - 24.0 * s).max(0.0) };
                    let lines = page.info_rows.get(&item).or_else(|| page.hint_rows.get(&item)).map_or(&[][..], Vec::as_slice);
                    let bottom = card_title(g, card, s, (tx, tw), (card_lines(&page.name_rows, item), lines.len()), ui, ink);
                    let (_, notice) = self.setting_detail(page, setting, selected);
                    let mut detail_x = tx;
                    if setting.key == "info.sync-status" {
                        let color = match &self.sync_view.status {
                            crate::sync::Status::Error(_) if self.config.sync.ready() => theme.close_hover,
                            crate::sync::Status::Syncing | crate::sync::Status::Synced(_) if self.config.sync.ready() => theme.accent,
                            _ if self.config.sync.ready() && self.config.sync.last_synced > 0 => theme.accent,
                            _ => theme.text_dim,
                        };
                        let dot = (7.0 * s).round();
                        g.dl.circle(Rect::new(tx, bottom + ((HINT_LINE * s - dot) / 2.0).round(), dot, dot), color);
                        detail_x += (15.0 * s).round();
                    }
                    let detail_ink = if notice { theme.accent } else if enabled { theme.text_dim } else { theme.text_dim.alpha(0x80) };
                    for (k, text) in lines.iter().enumerate() {
                        let r = Rect::new(detail_x, bottom + k as f32 * (HINT_LINE * s).round(), (tw - (detail_x - tx)).max(1.0), (HINT_LINE * s).round());
                        let y = baseline(g, r, small);
                        g.text(r.x, y, text, small, detail_ink, r.w);
                    }
                    let c = row.control;
                    match setting.control {
                        Control::ReadOnly(_) => {}
                        Control::Run { action, label } => {
                            control_box(g, c, theme, s, c.contains(mx, my) || pressed, false);
                            let label = if self.start_menu_shortcut && *action == crate::keymap::Action::StartMenuShortcut {
                                t("Remove shortcut")
                            } else {
                                t(label)
                            };
                            if setting.control.external() {
                                let icon_w = (12.0 * s).round();
                                let gap = (8.0 * s).round();
                                let w = g.measure(label, ui).min(c.w - icon_w - gap - 16.0 * s);
                                let x = c.x + ((c.w - w - gap - icon_w) / 2.0).round();
                                let y = baseline(g, c, ui);
                                g.text(x, y, label, ui, theme.text, w);
                                centered(g, Rect::new(x + w + gap, c.y, icon_w, c.h), "\u{E8A7}", link_icon, theme.text_dim);
                            } else {
                                centered(g, c, label, ui, theme.text);
                            }
                        }
                        Control::Toggle => {
                            let on = values.displayed(setting.key).and_then(|v| v.as_bool()) == Some(true);
                            let k = controls.switch(item, on);
                            let track = Rect::new(c.right() - (40.0 * s).round(), c.y + ((c.h - (20.0 * s).round()) / 2.0).round(), (40.0 * s).round(), (20.0 * s).round());
                            let round = track.h / 2.0;
                            let accent = if enabled { theme.accent } else { theme.text_dim.alpha(0x80) };
                            let off_ink = if enabled { theme.text_dim } else { theme.text_dim.alpha(0x80) };
                            let alpha = |color: Color, amount: f32| color.alpha((amount.clamp(0.0, 1.0) * (color.0 >> 24) as f32).round() as u8);
                            if enabled && hot == Some(item) {
                                g.dl.round_rect(track, theme.button_hover, round);
                            }
                            g.dl.outline(track, alpha(off_ink, 1.0 - k), round, line);
                            g.dl.round_rect(track, alpha(accent, k), round);
                            let knob = (if enabled && hot == Some(item) { 14.0 } else { 12.0 } * s).round();
                            let travel = track.w - knob - (8.0 * s).round();
                            let knob_rect = Rect::new(track.x + (4.0 * s).round() + travel * k, track.y + ((track.h - knob) / 2.0).round(), knob, knob);
                            g.dl.circle(knob_rect, if k >= 0.5 { theme.on_accent } else { off_ink });
                            let state = if on { t("On") } else { t("Off") };
                            let w = g.measure(state, ui).min((track.x - c.x - 12.0 * s).max(0.0));
                            let y = baseline(g, c, ui);
                            g.text(track.x - (12.0 * s).round() - w, y, state, ui, ink, w);
                            if focused {
                                g.dl.outline(Rect::new(track.x - 3.0 * s, track.y - 3.0 * s, track.w + 6.0 * s, track.h + 6.0 * s), theme.text, round + 3.0 * s, line);
                            }
                        }
                        control => {
                            let editing = selected && page.editing_current();
                            let open = selected && (page.choice_menu.is_some() || !page.font_matches.is_empty());
                            let dropdown = control.dropdown() || matches!(control, Control::Font { .. });
                            control_box(g, c, theme, s, enabled && c.contains(mx, my), editing || open);
                            let right = if dropdown { 28.0 } else { 10.0 } * s;
                            let mut inner = Rect::new(c.x + 10.0 * s, c.y, (c.w - 10.0 * s - right).max(0.0), c.h);
                            if dropdown {
                                let arrow = if enabled { theme.text_dim } else { ink };
                                g.dl.chevron((c.right() - 14.0 * s, c.y + c.h / 2.0), 9.0 * s, if open { 270.0 } else { 90.0 }, 1.4 * s, arrow);
                            }
                            let text = if editing { std::borrow::Cow::Borrowed(page.edit_text()) }
                                else if matches!(control, Control::Table | Control::StringList) { std::borrow::Cow::Borrowed(values.list_text(setting)) }
                                else { std::borrow::Cow::Owned(self.setting_text_from(setting, &mut values)) };
                            if matches!(control, Control::Color) {
                                inner = color_field(g, inner, &text, theme, s);
                            }
                            let y = baseline(g, inner, ui);
                            if editing {
                                if page.font_replace && !text.is_empty() {
                                    let w = g.measure(&text, ui).min(inner.w);
                                    g.dl.rect(Rect::new(inner.x, c.y + 4.0 * s, w, c.h - 8.0 * s), theme.selection);
                                }
                                let w = self.field_text(g, Some(Field::Setting(item)), inner, &text, y, ui);
                                g.dl.rect(Rect::new(inner.x + w + 1.0, c.y + ((c.h - caret_h) / 2.0).round(), line, caret_h), theme.accent);
                            } else if enabled && self.primary.enabled && matches!(control, Control::Text | Control::Color | Control::Font { .. } | Control::Table | Control::StringList) {
                                self.field_text(g, Some(Field::Setting(item)), inner, &text, y, ui);
                            } else {
                                g.text(inner.x, y, &text, ui, ink, inner.w);
                            }
                        }
                    }
                }
            }
        }
        self.settings_display = values.display.take().unwrap();
        let (mx, my) = self.layer_mouse(Owner::Choice);
        let layer = Layer::SettingsChoice;
        let opened = self.layers.opened(layer, !geo.suggestions.is_empty());
        let from = self.layers.start(&mut g.dl, layer, opened, POP);
        for &(index, r) in &geo.suggestions {
            let (selected, label) = if let Some(menu) = &page.choice_menu { (menu.index, menu.label(index)) } else { (page.font_index, page.font_matches[index].as_str().into()) };
            g.dl.rect(r, theme.surface);
            g.dl.rect(r, if index == selected { theme.accent.alpha(0x42) } else if r.contains(mx, my) { theme.button_hover } else { theme.overlay });
            let inner = r.inset(10.0 * s, 0.0);
            let y = baseline(g, inner, ui);
            g.text(inner.x, y, &label, ui, theme.text, inner.w);
        }
        if let (Some((_, first)), Some((_, last))) = (geo.suggestions.first(), geo.suggestions.last()) {
            let rect = Rect::new(first.x, first.y, first.w, last.bottom() - first.y);
            g.dl.outline(rect, theme.overlay_border, 0.0, line);
            self.layers.pop(&mut g.dl, layer, from, rect, 0, POP);
        }
        g.dl.set_clip(None);
        if let Some(text) = details {
            let (mx, my) = self.layer_mouse(Owner::Base);
            let pad = (10.0 * s).round();
            let width = (geo.page.w - 2.0 * pad).clamp(1.0, 360.0 * s);
            let lines = wrapped_info(g, text, small, (width - 2.0 * pad).max(1.0));
            let step = (17.0 * s).round();
            let height = 2.0 * pad + lines.len() as f32 * step;
            let x = (mx + pad).min(geo.page.right() - width - pad).max(geo.page.x);
            let y = if my + 2.0 * pad + height < geo.page.bottom() { my + 2.0 * pad } else { (my - height - pad).max(geo.page.y) };
            let tip = Rect::new(x.round(), y.round(), width, height);
            g.dl.round_rect(tip, theme.overlay, radius);
            g.dl.outline(tip, theme.overlay_border, radius, line);
            for (i, text) in lines.iter().enumerate() {
                let row = Rect::new(tip.x + pad, tip.y + pad + i as f32 * step, width - 2.0 * pad, step);
                let y = baseline(g, row, small);
                g.text(row.x, y, text, small, theme.text, row.w);
            }
        }
        if let Some(tip) = shortcut_tip {
            let width = (g.measure(&tip, small) + 16.0 * s).min(geo.page.w);
            let height = 26.0 * s;
            let rect = Rect::new((mx + 8.0 * s).min(geo.page.right() - width), (my + 18.0 * s).min(geo.page.bottom() - height), width, height);
            g.dl.round_rect(rect, theme.overlay, radius);
            g.dl.outline(rect, theme.overlay_border, radius, line);
            centered(g, rect, &tip, small, theme.text);
        }
        let layer = Layer::SettingsVault;
        let dialog = page.vault_dialog.as_ref();
        let from = self.layers.start(&mut g.dl, layer, dialog.map(|dialog| dialog.opened_at), POP);
        if let Some(dialog) = dialog {
            let (rect, sensitive) = self.draw_vault_dialog(g, geo.page, dialog, page.vault.unlocked);
            self.layers.pop(&mut g.dl, layer, from, rect, 1, POP);
            if sensitive {
                self.layers.forget_snapshot(layer);
            }
            return;
        }
        let editing = page.scheme_editor.is_some() || page.editor.is_some() || page.group_editor.is_some();
        if !editing {
            if let Some(bar) = geo.scrollbar(s) {
                self.draw_settings_scrollbar(&mut g.dl, bar, scroll);
            }
        }
        let layer = Layer::SettingsEditor;
        let from = self.layers.start(&mut g.dl, layer, self.layers.opened(layer, editing), POP);
        let frame = if let Some(editor) = &page.scheme_editor {
            Some(self.draw_scheme_editor(g, geo.page, editor))
        } else if editing {
            self.draw_profile_editor(g, geo.page, page, controls)
        } else {
            None
        };
        if let Some(frame) = frame {
            self.layers.pop(&mut g.dl, layer, from, frame, 1, POP);
        }
    }

    fn draw_settings_scrollbar(&self, dl: &mut aster_gfx::render::DrawList, bar: crate::settings::Scrollbar, scroll: f32) {
        let hot = matches!(self.drag, Drag::SettingsScrollbar { .. }) || bar.track.contains(self.layer_mouse(Owner::Base).0, self.layer_mouse(Owner::Base).1);
        let thumb = bar.thumb(scroll);
        if hot {
            dl.round_rect(bar.track, self.theme.overlay, bar.track.w / 2.0);
        }
        dl.round_rect(thumb, if hot { self.theme.text_dim } else { self.theme.overlay_border }, thumb.w / 2.0);
    }

    fn draw_config_editor<B: TextBackend>(&mut self, g: &mut Gfx<B>, area: Rect) {
        use crate::config_editor::Side;
        let s = self.ui();
        let ui = FontStyle::new(FontFamily::Ui, (13.0 * s).round(), false);
        let small = FontStyle::new(FontFamily::Ui, (12.0 * s).round(), false);
        let mono = FontStyle::new(FontFamily::Mono, (13.0 * s).round(), false);
        self.config_editor.cell_width = g.measure("M", mono).max(s);
        let path = self.config_path.as_deref().unwrap_or_else(|| t("Config folder unavailable"));
        let path = wrapped_info(g, path, small, area.w);
        self.config_editor.path_rows = path.len();
        let Some(layout) = self.config_editor_layout() else { return };
        let editor = &self.config_editor;
        let theme = self.theme;
        let (mx, my) = self.layer_mouse(Owner::Base);
        let warning = Color::rgb(if theme.dark { 0xFF9490 } else { 0xA52320 });
        let line = s.round().max(1.0);
        let radius = 5.0 * s;
        g.dl.set_clip(Some(area));
        for (row, path) in path.iter().take(3).enumerate() {
            let rect = Rect::new(layout.path.x, layout.path.y + (3.0 + row as f32 * 16.0) * s, layout.path.w, 16.0 * s);
            let y = baseline(g, rect, small);
            g.text(rect.x, y, path, small, theme.text_dim, rect.w);
        }
        let buttons = [
            (Some(layout.save), editor.save_label(), editor.can_save(self.config.read_only()), true),
            (Some(layout.defaults), if editor.defaults.is_some() { t("Hide defaults") } else { t("Show the defaults") }, true, false),
            (Some(layout.reveal), t("Show file"), self.config_path.is_some(), false),
            (Some(layout.open), t("Open in the editor"), self.config_path.is_some(), false),
            (layout.reload, t("Reload from disk"), true, false),
        ];
        for (rect, label, enabled, primary) in buttons {
            let Some(rect) = rect else { continue };
            let accent = primary && enabled;
            let fill = if enabled && rect.contains(mx, my) { theme.button_hover } else if accent { theme.accent.alpha(0x30) } else { theme.overlay };
            g.dl.round_rect(rect, fill, radius);
            g.dl.outline(rect, if accent { theme.accent } else { theme.overlay_border }, radius, line);
            centered(g, rect.inset(5.0 * s, 0.0), label, ui, if enabled { theme.text } else { theme.text_dim });
        }
        let (status, failed) = editor.status(&self.config);
        for (row, message) in wrapped_info(g, &status, small, layout.status.w).iter().take(2).enumerate() {
            let r = Rect::new(layout.status.x, layout.status.y + row as f32 * 17.0 * s, layout.status.w, 17.0 * s);
            let y = baseline(g, r, small);
            g.text(r.x, y, message, small, if failed { warning } else { theme.text_dim }, r.w);
        }
        self.draw_editor_text(g, layout.file, &editor.file, t("Config file"), editor.focus == Some(Side::Current), editor.error_line());
        if let Some((view, defaults)) = layout.reference.zip(editor.defaults.as_ref()) {
            self.draw_editor_text(g, view, defaults, t("Defaults · read-only"), editor.focus == Some(Side::Defaults), None);
        }
        g.dl.set_clip(None);
    }

    fn draw_editor_text<B: TextBackend>(&self, g: &mut Gfx<B>, view: crate::config_editor::EditorView, editor: &crate::text_editor::TextEditor, title: &str, focused: bool, error_line: Option<usize>) {
        let s = self.ui();
        let theme = self.theme;
        let ui = FontStyle::new(FontFamily::Ui, (12.0 * s).round(), true);
        let mono = FontStyle::new(FontFamily::Mono, (13.0 * s).round(), false);
        let line_width = s.round().max(1.0);
        let warning = Color::rgb(if theme.dark { 0xFF9490 } else { 0xA52320 });
        g.dl.set_clip(Some(view.frame));
        g.dl.round_rect(view.frame, theme.overlay, 6.0 * s);
        g.dl.outline(view.frame, if focused { theme.accent } else { theme.overlay_border }, 6.0 * s, line_width);
        let ty = baseline(g, view.title, ui);
        g.text(view.title.x, ty, title, ui, theme.text_dim, view.title.w);
        g.dl.rect(Rect::new(view.title.x, view.text.y - line_width, view.title.w, line_width), theme.overlay_border);
        let selection = editor.selection();
        let (cursor_row, cursor_col) = editor.cursor_position();
        for (visible_row, (start, text)) in editor.lines_from(editor.top).take(view.rows()).enumerate() {
            let row = editor.top + visible_row;
            let rect = Rect::new(view.text.x, view.text.y + visible_row as f32 * view.row_height, view.text.w, view.row_height);
            let error = error_line == Some(row);
            if error || focused && row == cursor_row {
                g.dl.rect(rect, if error { warning.alpha(0x22) } else { theme.accent.alpha(0x14) });
            }
            let end = start + text.len();
            let character = |offset: usize| text[..offset - start].chars().count();
            let selected_start = selection.start.max(start);
            let selected_end = selection.end.min(end);
            if !selection.is_empty() && (selected_start < selected_end || selection.contains(&end)) {
                let left = character(selected_start.min(end)).saturating_sub(editor.left).min(view.cols());
                let right = (character(selected_end) + usize::from(selection.contains(&end))).saturating_sub(editor.left).min(view.cols());
                if right > left {
                    g.dl.rect(Rect::new(rect.x + left as f32 * view.cell_width, rect.y, (right - left) as f32 * view.cell_width, rect.h), theme.selection);
                }
            }
            let number = (row + 1).to_string();
            let number_width = g.measure(&number, mono);
            let y = baseline(g, rect, mono);
            let number_x = (view.text.x - 9.0 * s - number_width).max(view.frame.x + 3.0 * s);
            g.text(number_x, y, &number, mono, if error { warning } else { theme.text_dim }, (view.text.x - number_x - 4.0 * s).max(0.0));
            let text: String = text.chars().skip(editor.left).take(view.cols()).collect();
            g.text(rect.x, y, &text, mono, theme.text, rect.w);
            if focused && row == cursor_row && (editor.left..editor.left + view.cols()).contains(&cursor_col) {
                let mut x = rect.x + (cursor_col - editor.left) as f32 * view.cell_width;
                if matches!(self.top_layer(), Owner::PasteEditor) || !self.top_layer().covers_panes() { x = rect.x + self.compose_text(g, rect, x - rect.x, y, mono); }
                g.dl.rect(Rect::new(x.round(), rect.y + 3.0 * s, line_width, (rect.h - 6.0 * s).max(0.0)), theme.accent);
            }
        }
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

    fn draw_overlay<B: TextBackend>(&mut self, g: &mut Gfx<B>, now: Instant) {
        let layer = Layer::Overlay;
        let overlay = self.overlay.as_ref();
        let from = self.layers.start(&mut g.dl, layer, overlay.map(|overlay| overlay.opened_at), POP);
        let Some(o) = overlay else {
            self.hover_state.overlay = Default::default();
            return;
        };
        let animate = self.animations();
        let (geo, hover) = if o.kind.scrolls_smoothly() {
            let layout = crate::overlay_list::OverlayList::cached(self.chrome.content, self.ui(), o, o.tab_anchor(self.chrome.tab_menu));
            let target = layout.target(o);
            let scroll = self.list_motion.overlay.sample(target, layout.max, animate && o.scroll_offset.is_some(), now, &mut self.motion);
            let hover = layout.hit_row(scroll, self.layer_mouse(Owner::Overlay));
            (layout.geometry(scroll), hover)
        } else {
            let geo = overlay_geometry(self, o);
            let hover = overlay_row_at(&geo, self.layer_mouse(Owner::Overlay)).map(|(i, _)| i);
            (geo, hover)
        };
        let hot = hover.map(|i| o.shown[i].0);
        self.motion |= self.hover_state.overlay.aim(hot, animate, now);
        self.draw_overlay_content(g, o, &geo, now);
        self.layers.pop(&mut g.dl, layer, from, geo.frame, 0, POP);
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

    fn draw_overlay_content<B: TextBackend>(&self, g: &mut Gfx<B>, o: &Overlay, geo: &OverlayGeometry, now: Instant) {
        let (mx, my) = self.layer_mouse(Owner::Overlay);
        let s = self.ui();
        let theme = self.theme;
        let radius = (8.0 * s).round();
        g.dl.shadow(Rect::new(geo.frame.x, geo.frame.y + 6.0 * s, geo.frame.w, geo.frame.h), theme.shadow, radius, (18.0 * s).round());
        g.dl.round_rect(geo.frame, theme.overlay, radius);
        g.dl.outline(geo.frame, theme.overlay_border, radius, (1.0 * s).round().max(1.0));
        let ui = FontStyle::new(FontFamily::Ui, (13.5 * s).round(), false);
        let small = FontStyle::new(FontFamily::Ui, (11.5 * s).round(), false);
        let tx = geo.input.x + (14.0 * s).round();
        let y = baseline(g, geo.input, ui);
        let mut available = geo.input.w - 28.0 * s;
        if matches!(o.kind, OverlayKind::CommandOutput(..)) {
            let buttons = output_filter_buttons(geo.input, s);
            available = (buttons[0].x - tx - 4.0 * s).max(0.0);
            let filter = self.session_search.filter;
            let context = tf("Context: {n}", &[("n", &filter.context.to_string())]);
            for (r, label, active) in [(buttons[0], t("Invert"), filter.invert), (buttons[1], context.as_str(), filter.context > 0)] {
                g.dl.outline(r, if active { theme.accent } else { theme.overlay_border }, 4.0 * s, s.max(1.0));
                centered(g, r, label, small, if active { theme.accent } else { theme.text_dim });
            }
        }
        if o.query.is_empty() && self.preedit.is_empty() {
            g.text(tx, y, o.placeholder(), ui, theme.text_dim, available);
        }
        let w = self.field_text(g, o.accepts_input().then_some(Field::Palette(o.kind)), Rect::new(tx, geo.input.y, available, geo.input.h), &o.query, y, ui);
        let caret_h = (18.0 * s).round();
        g.dl.rect(Rect::new(tx + w + 1.0, geo.input.y + ((geo.input.h - caret_h) / 2.0).round(), (1.0 * s).round().max(1.0), caret_h), theme.accent);
        g.dl.rect(Rect::new(geo.frame.x, geo.input.bottom(), geo.frame.w, (1.0 * s).round().max(1.0)), theme.overlay_border);
        if o.shown.is_empty() {
            let r = Rect::new(geo.frame.x, geo.input.bottom(), geo.frame.w, geo.frame.bottom() - geo.input.bottom());
            let message = match o.kind {
                OverlayKind::WorkspaceName { .. } => t("Choose a unique workspace name"),
                OverlayKind::SnippetName => t("Enter a snippet name"),
                OverlayKind::AllWindowsSnapshotName | OverlayKind::SnapshotName => t("An existing snapshot with this name is replaced"),
                OverlayKind::SerialPort(_) if o.items.is_empty() => t("Searching for serial ports…"),
                OverlayKind::SerialSpeed(_) => t("Enter a speed from 50 to 4000000 baud"),
                OverlayKind::SshPorts(pane) if !self.ssh_forwards.get(&pane).is_some_and(|items| !items.is_empty()) => t("No SSH port forwards"),
                OverlayKind::FindFile(_) => o.finder.as_ref().map_or_else(|| t("Searching files…"), |f| f.status.as_str()),
                kind if kind.searches_output() => self.session_search_status(),
                OverlayKind::CommandHistory(_) => t("No completed commands in this pane"),
                _ => t("No matches"),
            };
            centered(g, r, message, ui, theme.text_dim);
            return;
        }
        g.dl.set_clip(Some(geo.list));
        let bold = FontStyle::new(FontFamily::Ui, (12.0 * s).round(), true);
        for (title, r) in &geo.headers {
            let y = baseline(g, *r, bold);
            g.text(r.x + (10.0 * s).round(), y, title, bold, theme.text_dim, r.w);
        }
        for r in &geo.dividers {
            g.dl.rect(*r, theme.overlay_border);
        }
        let profiles = o.kind.is_profile_picker();
        for (i, r) in &geo.items {
            let (item, ranges) = &o.shown[*i];
            let pick = &o.items[*item];
            let chosen = *i == o.selected;
            if chosen {
                g.dl.round_rect(*r, theme.accent.alpha(0x38), (5.0 * s).round());
            } else if let Some(fill) = hover_fill(&self.hover_state.overlay, *item, now, theme.button_hover) {
                g.dl.round_rect(*r, fill, (5.0 * s).round());
            }
            if o.kind.has_detail_rows() {
                let inner = r.inset((10.0 * s).round(), (4.0 * s).round());
                let top = Rect::new(inner.x, inner.y, inner.w, (inner.h * 0.54).round());
                let bottom = Rect::new(inner.x, top.bottom(), inner.w, inner.bottom() - top.bottom());
                let label_y = baseline(g, top, ui);
                let hint_y = baseline(g, bottom, small);
                let highlight = ranges.first().filter(|_| matches!(o.kind, OverlayKind::CommandOutput(..)));
                if let Some(range) = highlight {
                    let before = g.text(top.x, label_y, &pick.label[..range.start], ui, theme.text, top.w);
                    let matched = g.text(top.x + before, label_y, &pick.label[range.clone()], ui, theme.accent, (top.w - before).max(0.0));
                    g.text(top.x + before + matched, label_y, &pick.label[range.end..], ui, theme.text, (top.w - before - matched).max(0.0));
                } else {
                    g.text(top.x, label_y, pick.display_label(), ui, theme.text, top.w);
                }
                let shortcut = if chosen {
                    match o.kind {
                        OverlayKind::CommandHistory(_) => Some(t("Enter search · Ctrl-C copy · Ctrl-B bookmark · Ctrl-E Markdown · Ctrl-O open in tab · Ctrl-Shift-O split")),
                        OverlayKind::CommandOutput(..) => Some(t("Enter to jump · Ctrl-C to copy match")),
                        OverlayKind::SavedCommands(_) => Some(t("Enter paste · Shift-Enter run · Ctrl-Enter copy")),
                        _ => None,
                    }
                } else { None };
                if let Some(shortcut) = shortcut {
                    if pick.hint.is_empty() {
                        g.text(bottom.x, hint_y, shortcut, small, theme.text_dim, bottom.w);
                    } else {
                        let shortcut_w = g.measure(shortcut, small).min(bottom.w * 0.62);
                        let hint_w = (bottom.w - shortcut_w - 8.0 * s).max(0.0);
                        g.text(bottom.x, hint_y, &pick.hint, small, theme.text_dim, hint_w);
                        g.text(bottom.right() - shortcut_w, hint_y, shortcut, small, theme.text_dim, shortcut_w);
                    }
                } else {
                    g.text(bottom.x, hint_y, &pick.hint, small, theme.text_dim, bottom.w);
                }
                continue;
            }
            let first_line = if pick.note.is_empty() { *r } else {
                let top = Rect::new(r.x, r.y, r.w, (r.h - 15.0 * s).max(0.0));
                let note = Rect::new(r.x + 10.0 * s, top.bottom(), (r.w - 20.0 * s).max(0.0), r.bottom() - top.bottom());
                let y = baseline(g, note, small);
                g.text(note.x, y, &pick.note, small, theme.text_dim, note.w);
                top
            };
            let y = baseline(g, first_line, ui);
            let mut x = r.x + (10.0 * s).round();
            if profiles {
                let side = (22.0 * s).round();
                let mark = Rect::new(x, r.y + ((r.h - side) / 2.0).round(), side, side);
                match pick.tint {
                    Some(rgb) => {
                        g.dl.round_rect(mark, Color::rgb(rgb), (5.0 * s).round());
                        let size = if pick.badge.chars().count() > 2 { 8.5 } else { 10.0 };
                        centered(g, mark, &pick.badge, FontStyle::new(FontFamily::Ui, (size * s).round(), true), Color::rgb(0xFFFFFF));
                    }
                    None => centered(g, mark, &pick.badge, FontStyle::new(FontFamily::Ui, (13.0 * s).round(), false), theme.text_dim),
                }
                x = mark.right() + (10.0 * s).round();
            }
            if matches!(o.kind, OverlayKind::Workspaces | OverlayKind::DeleteWorkspace) {
                let d = (8.0 * s).round();
                let color = pick.tint.map(Color::rgb).unwrap_or(theme.text_dim);
                g.dl.circle(Rect::new(x, r.y + ((r.h - d) / 2.0).round(), d, d), color);
                x += d + (8.0 * s).round();
                if !pick.badge.is_empty() {
                    let d = (5.0 * s).round();
                    g.dl.circle(Rect::new(x, r.y + ((r.h - d) / 2.0).round(), d, d), theme.accent);
                    x += d + (6.0 * s).round();
                }
            }
            let mut right = r.right() - (10.0 * s).round();
            let import_check = o.terminal_import.as_ref().and_then(|preview| pick.value.parse::<usize>().ok().and_then(|i| preview.entries.get(i))).map(|entry| entry.checked);
            if import_check.is_some() || matches!(o.kind, OverlayKind::TransferCollision(_)) && pick.value == "all" {
                let side = (16.0 * s).round().min(r.h);
                let check = Rect::new(x, r.y + ((r.h - side) / 2.0).round(), side, side);
                let checked = import_check.unwrap_or(pick.badge == "☑");
                g.dl.outline(check, if checked { theme.accent } else { theme.text_dim }, 3.0 * s, s.round().max(1.0));
                if checked { centered(g, check, "✓", ui, theme.accent); }
                x = check.right() + 8.0 * s;
            }
            if let Some(entry) = o.scheme_import.as_ref().and_then(|preview| item.checked_sub(1).and_then(|i| preview.entries.get(i))) {
                let side = (16.0 * s).round().min(r.h);
                let check = Rect::new(x, r.y + ((r.h - side) / 2.0).round(), side, side);
                g.dl.outline(check, if entry.checked { theme.accent } else { theme.text_dim }, 3.0 * s, s.round().max(1.0));
                if entry.checked { centered(g, check, "✓", ui, theme.accent); }
                x = check.right() + 8.0 * s;
                let width = ((right - x) * 0.44).clamp(0.0, 180.0 * s);
                let rect = Rect::new(right - width, r.y + 2.0 * s, width, (r.h - 4.0 * s).max(0.0));
                let palette = entry.palette;
                self.draw_scheme_swatches(g, rect, small, (color(palette.background), color(palette.foreground), palette.ansi.map(color)));
                right = rect.x - 8.0 * s;
            }
            if profiles && chosen {
                let label = t("Enter →");
                let tag = FontStyle::new(FontFamily::Ui, (10.0 * s).round(), true);
                let tw = g.measure(label, tag) + (12.0 * s).round();
                let tag_rect = Rect::new(right - tw, r.y + ((r.h - 18.0 * s) / 2.0).round(), tw.round(), (18.0 * s).round());
                g.dl.round_rect(tag_rect, theme.surface, (4.0 * s).round());
                g.dl.outline(tag_rect, theme.overlay_border, (4.0 * s).round(), (1.0 * s).round().max(1.0));
                centered(g, tag_rect, label, tag, theme.text);
                right = tag_rect.x - (8.0 * s).round();
            }
            if profiles && pick.default_profile {
                let label = t("default");
                let w = g.measure(label, small);
                if right - x > w + 35.0 * s {
                    let y = baseline(g, *r, small);
                    g.text(right - w, y, label, small, theme.text_dim, w + 1.0);
                    right -= w + 8.0 * s;
                }
            }
            let port_action = matches!(o.kind, OverlayKind::SshPorts(_)) && !pick.badge.is_empty();
            if port_action {
                let action = crate::ssh_toolbar::forward_action_rect(*r, s);
                g.dl.round_rect(action, if action.contains(mx, my) { theme.button_hover } else { theme.surface }, 4.0 * s);
                g.dl.outline(action, theme.overlay_border, 4.0 * s, s.round().max(1.0));
                centered(g, action, &pick.badge, small, theme.text);
                right = action.x - 8.0 * s;
            }
            let trailing_hint = (!profiles && !port_action && !pick.hint.is_empty() && pick.hint != pick.label).then(|| {
                let room = (right - x).max(0.0);
                let least = room * if import_check.is_some() { 0.60 } else { 0.42 };
                g.measure(&pick.hint, small).min(least.max(room - g.measure(&pick.label, ui) - 8.0 * s))
            });
            let label_room = if let Some(hint) = trailing_hint {
                (right - x - hint - 8.0 * s).max(0.0)
            } else if port_action && !pick.hint.is_empty() {
                ((right - x) * 0.52).max(0.0)
            } else {
                (right - x).max(0.0)
            };
            let label_w = g.measure(&pick.label, ui).min(label_room);
            g.text(x, y, &pick.label, ui, if pick.disabled { theme.text_dim } else { theme.text }, label_room);
            if !pick.hint.is_empty() && pick.hint != pick.label {
                let hy = baseline(g, first_line, small);
                if profiles {
                    let hx = x + label_w + (10.0 * s).round();
                    if right - hx > 24.0 * s {
                        g.text(hx, hy, &pick.hint, small, theme.text_dim, right - hx);
                    }
                } else if port_action {
                    let hx = x + label_w + 9.0 * s;
                    g.text(hx, hy, &pick.hint, small, theme.text_dim, (right - hx).max(0.0));
                } else if let Some(hint_w) = trailing_hint {
                    g.text(right - hint_w, hy, &pick.hint, small, theme.text_dim, hint_w + 1.0);
                }
            }
        }
        g.dl.set_clip(None);
    }
}

pub fn hint_height(scale: f32) -> f32 {
    (30.0 * scale).round()
}

#[cfg(test)]
#[path = "../test/view.rs"]
mod tests;
