use crate::pointer::Owner;
use crate::app::{App, Metrics};
use crate::hover::fill as hover_fill;
use crate::i18n::{t, tf};
use crate::layers::Layer;
use crate::motion::{POP, UNFOLD};
use aster_gfx::render::{Color, Rect};
use aster_gfx::text::{FontFamily, FontStyle, Gfx, TextBackend};
use super::profiles::ProfileFieldControl;
use super::{baseline, wrapped_info, centered};

impl App {
    pub(super) fn draw_paste_editor<B: TextBackend>(&mut self, g: &mut Gfx<B>) {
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

    pub(super) fn draw_paste<B: TextBackend>(&mut self, g: &mut Gfx<B>, m: Metrics) {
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

    pub(super) fn draw_close<B: TextBackend>(&mut self, g: &mut Gfx<B>) {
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

    pub(super) fn draw_menu<B: TextBackend>(&mut self, g: &mut Gfx<B>, now: std::time::Instant) {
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

    pub(super) fn draw_window_vault<B: TextBackend>(&mut self, g: &mut Gfx<B>, area: Rect) {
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

    pub(super) fn draw_vault_dialog<B: TextBackend>(&self, g: &mut Gfx<B>, area: Rect, dialog: &crate::vault_settings::VaultDialog, unlocked: bool) -> (Rect, bool) {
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
        let dropped = self.vault_prompt.is_some() && self.prompt_dropped_text(Owner::Vault);
        let status = if dialog.waiting { Some(t("Please wait…")) } else if dropped { Some(t("Keys typed too early were ignored. Type again.")) } else { dialog.issue.map(|issue| issue.message()).or_else(|| dialog.kind.note()) };
        if let Some(status) = status {
            let r = layout.status;
            let y = baseline(g, r, small);
            let ink = if dropped || dialog.issue.is_some() { Color::rgb(if theme.dark { 0xFF9490 } else { 0xA52320 }) } else { theme.text_dim };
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
}
