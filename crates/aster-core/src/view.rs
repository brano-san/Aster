use crate::pointer::Owner;
use crate::app::{App, Drag, Effect, Metrics};
use crate::i18n::{t, tf};
use crate::busy::Busy;
use crate::layers::Layer;
use crate::motion::POP;
use crate::primary_selection::{Field, FieldLayout};
use crate::theme::{badge_ink, color, Theme};
use aster_gfx::render::{Color, Rect};
use aster_gfx::text::{FontFamily, FontStyle, Gfx, TextBackend};
use aster_vt::{ProgramState, Rgb};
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
mod pane;
pub use overlay::{OverlayGeometry, overlay_geometry, overlay_hit};
pub(crate) use overlay::{output_filter_buttons, presented_overlay};
pub use notices::hint_height;
pub(crate) use pane::CellRun;

const G_CLOSE: &str = "\u{E8BB}";
const G_PLUS: &str = "\u{E710}";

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

fn draw_program_state(dl: &mut aster_gfx::render::DrawList, busy: &mut Busy, state: ProgramState, area: Rect, s: f32, theme: Theme) {
    let x = area.x + area.w * 0.5;
    let y = area.y + area.h * 0.5;
    let stroke = (1.7 * s).max(1.0);
    match state {
        ProgramState::Working => draw_busy_spinner(dl, busy, area, s, theme.accent),
        ProgramState::Waiting => dl.circle(Rect::new(x - 3.0*s, y - 3.0*s, 6.0*s, 6.0*s), theme.waiting),
        ProgramState::Done => dl.polyline(&[(x-5.0*s, y), (x-1.5*s, y+3.0*s), (x+5.0*s, y-4.0*s)], stroke, theme.done),
        ProgramState::Error => {
            dl.polyline(&[(x-3.5*s, y-3.5*s), (x+3.5*s, y+3.5*s)], stroke, theme.error);
            dl.polyline(&[(x-3.5*s, y+3.5*s), (x+3.5*s, y-3.5*s)], stroke, theme.error);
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

fn focus_ring(dl: &mut aster_gfx::render::DrawList, rect: Rect, radius: f32, theme: Theme, s: f32) {
    let reach = 4.0 * s;
    let ring = Rect::new(rect.x - reach, rect.y - reach, rect.w + 2.0 * reach, rect.h + 2.0 * reach);
    dl.outline(ring, theme.text, radius + reach, (2.0 * s).round().max(1.0));
}

fn tab_badge_style(s: f32) -> FontStyle {
    FontStyle::new(FontFamily::Ui, (8.5 * s).round(), true)
}

fn draw_tab_badge<B: TextBackend>(g: &mut Gfx<B>, r: Rect, label: &str, tint: u32, s: f32) {
    g.dl.round_rect(r, Color::rgb(tint), (3.0 * s).round());
    centered(g, r, label, tab_badge_style(s), badge_ink(tint));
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
                self.draw_pane_dividers(g, now);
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
        if floating.is_none() { self.draw_pane_dividers(g, now); }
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
        self.draw_config_notice(g);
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
            let fill = if hover && self.undo_pressed { self.theme.accent.alpha(0x50) } else if hover { self.theme.accent.alpha(0x38) } else { self.theme.button_hover };
            g.dl.round_rect(button, fill, 5.0 * scale);
            if self.undo_pressed || hover && self.focused {
                g.dl.outline(button.inset(-2.0 * scale, -2.0 * scale), self.theme.accent, 7.0 * scale, scale.max(1.0));
            }
            centered(g, button, t("Undo"), FontStyle::new(FontFamily::Ui, (13.0 * scale).round(), true), if hover { self.theme.text } else { self.theme.accent });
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
        let workspace = tf("Workspace: {name}", &[("name", crate::workspaces::workspace_label(self.workspace.as_deref()))]);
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
                Entry::Workspace => (workspace.as_str(), Action::SwitchWorkspace, "\u{25A6}"),
                Entry::Recent(n) => {
                    let p = &self.profiles[*n];
                    let (badge, tint) = self.profile_badge(*n);
                    g.dl.round_rect(mark, Color::rgb(tint), 5.0 * s);
                    let px = if badge.chars().count() > 2 { 8.5 } else { 10.0 };
                    centered(g, mark, &badge, FontStyle::new(FontFamily::Ui, (px * s).round(), true), badge_ink(tint));
                    (p.name.as_str(), Action::Tab(i as u8), "")
                }
            };
            if !symbol.is_empty() {
                centered(g, mark, symbol, ui, self.theme.hint(i == page.selected));
            }
            let x = mark.right() + 10.0 * s;
            let mut right = row.right() - 10.0 * s;
            if let Some(hint) = self.keymap.bindings_of(&action).next().map(format_binding) {
                let w = g.measure(&hint, small);
                if right - x - w >= 90.0 * s {
                    let y = baseline(g, row, small);
                    g.text(right - w, y, &hint, small, self.theme.hint(i == page.selected), w + 1.0);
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
            let ink = if chosen { theme.text } else { theme.text_dim };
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
