use crate::pointer::Owner;
use crate::app::App;
use crate::i18n::t;
use crate::panes::PaneId;
use aster_gfx::render::Rect;
use aster_gfx::text::{FontFamily, FontStyle, Gfx, TextBackend};
use std::time::Instant;
use super::{spinner, baseline, wrapped_info, centered, focus_ring};

impl App {
    pub(super) fn draw_ssh_toolbar<B: TextBackend>(&self, g: &mut Gfx<B>, pane: PaneId, toolbar: &crate::ssh_toolbar::Toolbar, open: bool) {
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

    pub(super) fn draw_ssh_status_tip<B: TextBackend>(&self, g: &mut Gfx<B>, area: Rect, now: Instant) {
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

    pub(super) fn draw_ssh_forward_form<B: TextBackend>(&self, g: &mut Gfx<B>, area: Rect, form: &crate::ssh_forward_form::ForwardForm) -> Rect {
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
            g.dl.outline(rect, if selected { theme.accent } else { theme.overlay_border }, 5.0 * s, line);
            if focused { focus_ring(&mut g.dl, rect, 5.0 * s, theme, s); }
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
        g.dl.outline(box_r, if checked || can_save && geo.save.contains(mx, my) { theme.accent } else { theme.overlay_border }, 3.0 * s, line);
        if can_save && form.focus == SAVE { focus_ring(&mut g.dl, box_r, 3.0 * s, theme, s); }
        if checked {
            centered(g, box_r, "✓", small, theme.on_accent);
        }
        let y = baseline(g, geo.save, ui);
        g.text(box_r.right() + 8.0 * s, y, t("Save to profile"), ui, if can_save { theme.text } else { theme.text_dim }, geo.save.w - 23.0 * s);

        if let Some(message) = form.error.or_else(|| (!can_save).then(|| t("Available for editable SSH profiles"))) {
            let y = baseline(g, geo.status, small);
            let color = if form.error.is_some() { theme.error } else { theme.text_dim };
            g.text(geo.status.x, y, message, small, color, geo.status.w);
        }
        button(g, geo.cancel, t("Cancel"), false, form.focus == CANCEL);
        button(g, geo.add, t("Add"), true, form.focus == ADD);
        geo.frame
    }

    pub(super) fn draw_ssh_host_key<B: TextBackend>(&self, g: &mut Gfx<B>, pane: Rect, panel: &crate::ssh_host_key::Panel, focused: bool) -> Rect {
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

    pub(super) fn draw_ssh_auth<B: TextBackend>(&self, g: &mut Gfx<B>, pane: Rect, panel: &crate::ssh_auth::Panel, geo: crate::ssh_auth::Geometry, focused: bool, phase: Option<f32>) -> Rect {
        use crate::ssh_auth::{Focus, Row};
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
        let title = if focused && self.prompt_dropped_text(Owner::Authentication) { t("Keys typed too early were ignored. Type again.") } else { t("SSH authentication") };
        g.text(geo.title.x, y, title, heading, theme.text, geo.title.w);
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
                    if focused && panel.focus == Focus::Link(index) { focus_ring(&mut g.dl, row.inset(0.0, 4.0 * s), radius, theme, s); }
                    let w = g.measure(url, ui).min(row.w);
                    g.text(row.x, y, url, ui, theme.accent, row.w);
                    g.dl.rect(Rect::new(row.x, y + 2.0 * s, w, line), theme.accent);
                }
                Row::Prompt(index) => {
                    let caption = row.w * 0.43;
                    g.text(row.x, y, &panel.label(*index), ui, theme.text, caption - 6.0 * s);
                    let field = Rect::new(row.x + caption, row.y + 2.0 * s, row.w - caption, row.h - 4.0 * s);
                    g.dl.round_rect(field, theme.surface, 4.0 * s);
                    let active = focused && panel.field() == Some(*index);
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
            g.dl.outline(check, if panel.remember { theme.accent } else { theme.overlay_border }, 3.0 * s, line);
            if focused && panel.focus == Focus::Remember { focus_ring(&mut g.dl, check, 3.0 * s, theme, s); }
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
}
