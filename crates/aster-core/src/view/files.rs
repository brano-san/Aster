use crate::pointer::Owner;
use crate::app::App;
use crate::hover::fill as hover_fill;
use crate::i18n::{t, tf};
use crate::busy::ProgressBar;
use crate::layers::Layer;
use crate::motion::POP;
use crate::panes::PaneId;
use crate::primary_selection::Field;
use aster_gfx::render::Rect;
use aster_gfx::text::{FontFamily, FontStyle, Gfx, TextBackend};
use std::time::Instant;
use super::{G_CLOSE, draw_busy_spinner, baseline, centered};

impl App {
    pub(super) fn draw_sliding_files<B: TextBackend>(&mut self, g: &mut Gfx<B>, now: Instant) {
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
            g.dl.outline(geo.path, theme.error, radius, line);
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
            let selected = page.selected_row(*row);
            if selected {
                g.dl.round_rect(r, theme.accent.alpha(0x30), radius);
            } else if let Some(fill) = hover_fill(&self.hover_state.files, *row, now, theme.button_hover) {
                g.dl.round_rect(r, fill, radius);
            }
            let y = baseline(g, r, ui);
            let icon = Rect::new(r.x + (14.0 * s).round(), r.y + ((r.h - 14.0 * s) / 2.0).round(), (16.0 * s).round(), (14.0 * s).round());
            if page.is_up(*row) {
                centered(g, icon, "\u{E74A}", icons, theme.hint(selected));
                g.text(name_x, y, crate::files::UP, ui, theme.text, r.w);
                continue;
            }
            let Some(entry) = page.entry(*row) else { continue };
            centered(g, icon, if entry.dir { "\u{E8B7}" } else { "\u{E8A5}" }, icons, if entry.dir { theme.accent_ink(selected) } else { theme.hint(selected) });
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
                g.text(column.right() - w - 10.0 * s, y, text, small, theme.hint(selected), w);
            }
        }
        self.file_labels.truncate(visible);
        g.dl.set_clip(None);
        let status = if page.loading && page.entries.is_empty() {
            Some((t("Loading").to_owned(), theme.text_dim))
        } else if let Some(e) = &page.error {
            Some((e.clone(), theme.error))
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
                TransferState::Failed(_) => theme.error,
                _ => theme.text_dim,
            };
            let state = format!("{}  ·  {}", t.description(), t.action_label());
            g.dl.round_rect(bar, theme.overlay_border, bar.h / 2.0);
            if fraction > 0.0 {
                g.dl.round_rect(Rect::new(bar.x, bar.y, (bar.w * fraction).max(bar.h), bar.h), if matches!(t.state, TransferState::Failed(_)) { theme.error } else { theme.accent }, bar.h / 2.0);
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
        let bottom = t("Enter open  ·  Ctrl-D download  ·  F4 edit  ·  F2 rename  ·  F3 sort  ·  F7 new folder  ·  F9 permissions  ·  Del delete  ·  Ctrl-U or drop to upload");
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

    pub(super) fn draw_global_transfers<B: TextBackend>(&mut self, g: &mut Gfx<B>, content: Rect) {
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
            let color = if matches!(transfer.state, TransferState::Failed(_)) { theme.error } else { theme.hint(selected == Some(row.id)) };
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
}
