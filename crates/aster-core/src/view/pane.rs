use crate::pointer::Owner;
use crate::app::{App, Drag, Effect, Metrics};
use crate::i18n::{t, tf};
use crate::panes::PaneId;
use crate::primary_selection::Field;
use crate::theme::color;
use aster_gfx::render::{Color, Rect};
use aster_gfx::text::{FontFamily, FontStyle, Gfx, TextBackend};
use aster_vt::{CursorShape, Flags, Rgb, Size};
use std::time::Instant;
use super::{pane_inner_with, rgb, draw_busy_spinner, draw_program_state, baseline, centered, tab_badge_style, draw_tab_badge};

pub(super) fn display_prefix(text: &str, columns: usize) -> std::borrow::Cow<'_, str> {
    let limit = columns.saturating_mul(3);
    if let Some((at, _)) = text.char_indices().nth(limit) {
        return std::borrow::Cow::Owned(format!("{}…", &text[..at]));
    }
    std::borrow::Cow::Borrowed(text)
}

#[cfg(test)]
thread_local! { pub(super) static BACKGROUND_LAYOUTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

const HIDDEN_CACHE_LIFETIME: std::time::Duration = std::time::Duration::from_secs(30);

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

fn stack_title_start<B: TextBackend>(g: &mut Gfx<B>, area: Rect, profile: &crate::profile::Profile, s: f32) -> f32 {
    let (badge, tint) = crate::picker::badge(profile);
    let mark = Rect::new(area.x + 7.0 * s, area.y + (area.h - 16.0 * s) * 0.5, (g.measure(&badge, tab_badge_style(s)) + 8.0 * s).round(), 16.0 * s);
    draw_tab_badge(g, mark, &badge, tint, s);
    mark.right() + 8.0 * s
}

impl App {
    pub(super) fn draw_pane_dividers<B: TextBackend>(&self, g: &mut Gfx<B>, now: Instant) {
        for &id in &self.layout.headers {
            self.draw_stack_header(g, id, self.pane_motion.pane(id, now));
        }
        for sp in &self.layout.splitters {
            g.dl.rect(self.pane_motion.splitter(&sp.path, now), self.theme.divider);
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

    pub(super) fn prepare_pane(&mut self, id: PaneId, size: Size, m: Metrics) {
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

    pub(super) fn prepare_background_tabs(&mut self, m: Metrics) {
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
        if !v.notice.is_empty() {
            let area = patch.inset(16.0 * s, 0.0);
            let lines = super::wrapped_info(g, &v.notice, ui, area.w.max(1.0));
            let line_h = (18.0 * s).round();
            let top = area.y + ((area.h - lines.len() as f32 * line_h) / 2.0).max(0.0).round();
            for (i, line) in lines.iter().enumerate() {
                centered(g, Rect::new(area.x, top + i as f32 * line_h, area.w, line_h), line, ui, theme.text_dim);
            }
        }
        for (i, line) in v.lines.iter().skip(v.top).take(page).enumerate() {
            let ink = match line.as_bytes().first() { Some(b'+') => color(palette.ansi[2]), Some(b'-') => color(palette.ansi[1]),
                Some(b'@') => theme.accent, _ => theme.text };
            let shown: String = line.chars().skip(v.left).take((patch.w / m.w).ceil().max(0.0) as usize + 1).collect();
            g.text(patch.x + 6.0 * s, patch.y + i as f32 * m.h + m.baseline, &shown, mono, ink, (patch.w - 8.0 * s).max(0.0));
        }
        g.dl.set_clip(None);
    }

    pub(super) fn draw_file_view<B: TextBackend>(&mut self, g: &mut Gfx<B>, id: PaneId, rect: Rect, inner: Rect, m: Metrics) {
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

    pub(super) fn draw_pane<B: TextBackend>(&mut self, g: &mut Gfx<B>, id: PaneId, (pane_rect, visual): (Rect, Rect), focused: bool, (m, sidebar_gap, show_from): (Metrics, f32, f32), (blink_alpha, blinking): (f32, bool)) {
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
        let background_alpha = if default_bg == self.palette.background { (self.theme.background.0 >> 24) as u8 } else { 255 };
        let see_through_bg = crate::theme::see_through(default_bg, background_alpha);
        let mut blend = self.config.font.text_blend();
        if image || self.theme.background.0 >> 24 < 255 { blend.mode = aster_gfx::text_blend::Blending::Linear; }
        let style = crate::row_cache::Style {
            blend,
            fit_icons: self.config.font.fit_icons,
            metrics: m, inner, clip: Rect::new(left,rect.y,(rect.right()-left).max(0.0),rect.h), palette,
            overrides: std::array::from_fn(|i| overrides[i]), size: t.size(), offset: t.display_offset(),
            ligatures: self.config.terminal.ligatures, contrast: self.config.terminal.minimum_contrast_ratio, background_alpha, atlas: g.atlas_generation(), search_colors: [theme.search_match,theme.search_current],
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
                    let procedural = aster_gfx::boxdraw::is_procedural(c);
                    let ink = if procedural { rgb(fg) } else {
                        let behind = if backdrop == default_bg { see_through_bg } else { backdrop };
                        rgb(contrasted(&mut contrast, fg, behind, min_contrast))
                    };
                    if ligatures && procedural {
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
            g.dl.round_rect(thumb, theme.text_dim.alpha(if hot { 0xD0 } else { 0xB0 }), thumb.w / 2.0);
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

    pub(super) fn draw_pane_header<B: TextBackend>(&mut self, g: &mut Gfx<B>, id: PaneId, rect: Rect, focused: bool, show_busy: bool, now: Instant) {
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
                draw_program_state(&mut g.dl, &mut self.busy, state, Rect::new(x, header.y, 12.0*s, header.h), s, theme);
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
}
