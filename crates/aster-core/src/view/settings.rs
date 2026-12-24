use crate::pointer::Owner;
use crate::app::{App, Drag};
use crate::hover::fill as hover_fill;
use crate::i18n::{t, tf};
use crate::layers::Layer;
use crate::motion::{POP, TOAST_IN, TOAST_OUT};
use crate::primary_selection::Field;
use crate::theme::color;
use aster_gfx::render::{Color, Rect};
use aster_gfx::text::{FontFamily, FontStyle, Gfx, TextBackend};
use std::time::Instant;
use super::profiles::ProfileFieldControl;
use super::{G_CLOSE, baseline, wrapped_info, color_field, centered};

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

impl App {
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

    pub(super) fn draw_scheme_swatches<B: TextBackend>(&self, g: &mut Gfx<B>, rect: Rect, font: FontStyle, (bg, fg, colors): (Color, Color, [Color; 16])) {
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

    pub(super) fn draw_page_tabs<'a, B: TextBackend>(&self, g: &mut Gfx<B>, controls: &mut crate::control_motion::Frame<'_>, bar: crate::control_motion::Tabs, tabs: &[Rect], (selected, labels): (usize, impl IntoIterator<Item = &'a str>), font: FontStyle) {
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

    pub(super) fn draw_settings<B: TextBackend>(&mut self, g: &mut Gfx<B>, now: Instant, controls: &mut crate::control_motion::Frame<'_>) {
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

    pub(super) fn draw_editor_text<B: TextBackend>(&self, g: &mut Gfx<B>, view: crate::config_editor::EditorView, editor: &crate::text_editor::TextEditor, title: &str, focused: bool, error_line: Option<usize>) {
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
}
