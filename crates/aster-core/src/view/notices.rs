use crate::pointer::Owner;
use crate::app::App;
use crate::i18n::{t, tf};
use crate::busy::ProgressBar;
use crate::layers::Layer;
use crate::motion::{POP, TOAST_IN, TOAST_OUT};
use aster_gfx::render::Rect;
use aster_gfx::text::{FontFamily, FontStyle, Gfx, TextBackend};
use aster_vt::Size;
use std::time::Instant;
use super::{spinner, draw_busy_spinner, baseline, wrapped_info, centered, focus_ring};

impl App {
    pub(super) fn draw_popup_hint<B: TextBackend>(&mut self, g: &mut Gfx<B>, pane: Rect, layer: Layer, text: Option<&str>) {
        let from = self.layers.start(&mut g.dl, layer, self.layers.opened(layer, text.is_some()), POP);
        if let Some(text) = text {
            let frame = self.draw_hint(g, pane, text, false);
            self.layers.pop(&mut g.dl, layer, from, frame, 0, POP);
        }
    }

    pub(super) fn draw_resize_overlay<B: TextBackend>(&self, g: &mut Gfx<B>, pane: Rect, size: Size) {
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

    pub(super) fn draw_hint<B: TextBackend>(&self, g: &mut Gfx<B>, pane: Rect, text: &str, busy: bool) -> Rect {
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

    pub(super) fn draw_offer<B: TextBackend>(&self, g: &mut Gfx<B>, pane: Rect, state: crate::app::PaneTransfer, typed: &str, busy: bool) -> Rect {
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

    pub(super) fn draw_drop_hint<B: TextBackend>(&self, g: &mut Gfx<B>) {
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

    pub(super) fn draw_chord_hint<B: TextBackend>(&mut self, g: &mut Gfx<B>, now: Instant) {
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

    pub(super) fn draw_crash_notice<B: TextBackend>(&mut self, g: &mut Gfx<B>) {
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

    pub(super) fn draw_workspace_offer<B: TextBackend>(&mut self, g: &mut Gfx<B>, now: std::time::Instant) {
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

    pub(super) fn draw_tab_toast<B: TextBackend>(&mut self, g: &mut Gfx<B>, now: std::time::Instant) {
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

    pub(super) fn draw_update_notice<B: TextBackend>(&mut self, g: &mut Gfx<B>) {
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
        let status_ink = if failed { theme.error } else { theme.text_dim };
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
            if notice.focus.map(|focus| focus.min(geo.buttons.len() - 1)) == Some(i) { focus_ring(&mut g.dl, *r, (5.0 * s).round(), theme, s); }
            centered(g, *r, button.label(notice.notes_open), ui, if primary { theme.on_accent } else { theme.text });
        }
        self.layers.pop(&mut g.dl, layer, from, geo.frame, 0, TOAST_IN);
    }

    pub(super) fn draw_config_notice<B: TextBackend>(&mut self, g: &mut Gfx<B>) {
        self.acknowledge_config_notice();
        let layer = Layer::ConfigNotice;
        let from = self.layers.start(&mut g.dl, layer, self.shown_config_notice().map(|notice| notice.opened_at), TOAST_OUT);
        let s = self.ui();
        let title = FontStyle::new(FontFamily::Ui, (14.0 * s).round(), true);
        let ui = FontStyle::new(FontFamily::Ui, (12.5 * s).round(), false);
        let width = crate::config_notice::notice_width(self.chrome.content, s) - 2.0 * (14.0 * s).round();
        let Some(text) = self.shown_config_notice().map(crate::config_notice::Notice::text) else { return };
        let lines = wrapped_info(g, &text, ui, width.max(1.0));
        if let Some(notice) = self.config_notice.as_mut() {
            notice.widths = notice.buttons().iter().map(|button| (g.measure(button.label(), ui) + 28.0 * s).ceil().max((72.0 * s).round())).collect();
            notice.lines = lines;
        }
        let (Some(geo), Some(notice)) = (self.config_notice_geometry(), self.shown_config_notice()) else { return };
        let theme = self.theme;
        let radius = (8.0 * s).round();
        let line = (1.0 * s).round().max(1.0);
        let ink = theme.error;
        g.dl.shadow(Rect::new(geo.frame.x, geo.frame.y + 4.0 * s, geo.frame.w, geo.frame.h), theme.shadow, radius, (16.0 * s).round());
        g.dl.round_rect(geo.frame, theme.overlay, radius);
        g.dl.outline(geo.frame, theme.overlay_border, radius, line);
        g.dl.round_rect(Rect::new(geo.frame.x, geo.frame.y + radius, (3.0 * s).round(), (geo.frame.h - 2.0 * radius).max(line)), ink, (1.5 * s).round());
        let y = baseline(g, geo.title, title);
        g.text(geo.title.x, y, notice.title(), title, theme.text, geo.title.w);
        for (k, text) in notice.lines.iter().take(crate::config_notice::LINES).enumerate() {
            let r = Rect::new(geo.text.x, geo.text.y + k as f32 * geo.line_h, geo.text.w, geo.line_h);
            let y = baseline(g, r, ui);
            g.text(r.x, y, text, ui, theme.text_dim, r.w);
        }
        let (mx, my) = self.layer_mouse(Owner::Base);
        for (i, (button, r)) in notice.buttons().iter().zip(geo.buttons).enumerate() {
            let radius = (5.0 * s).round();
            if i == 0 {
                g.dl.round_rect(r, theme.accent, radius);
            } else {
                g.dl.round_rect(r, if r.contains(mx, my) { theme.button_hover } else { theme.tab_active }, radius);
                g.dl.outline(r, theme.overlay_border, radius, line);
            }
            if notice.focus == Some(i) { focus_ring(&mut g.dl, r, radius, theme, s); }
            centered(g, r, button.label(), ui, if i == 0 { theme.on_accent } else { theme.text });
        }
        self.layers.pop(&mut g.dl, layer, from, geo.frame, 0, TOAST_IN);
    }
}

pub fn hint_height(scale: f32) -> f32 {
    (30.0 * scale).round()
}
