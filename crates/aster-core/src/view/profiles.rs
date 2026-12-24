use crate::pointer::Owner;
use crate::app::App;
use crate::i18n::t;
use crate::primary_selection::Field;
use crate::theme::color;
use aster_gfx::render::{Color, Rect};
use aster_gfx::text::{FontFamily, FontStyle, Gfx, TextBackend};
use aster_vt::Rgb;
use super::{G_PLUS, baseline, color_field, centered};

#[derive(Clone, Copy)]
pub(super) enum ProfileFieldControl {
    Text,
    ReadOnly,
    Choice { editable: bool, expanded: bool },
    Picker,
}

impl App {
    pub(super) fn draw_profile_tree_row<B: TextBackend>(&self, g: &mut Gfx<B>, page: &crate::settings::SettingsPage, tree: &crate::profiles_page::TreeRow, rect: Rect, (selected, (mx, my)): (bool, (f32, f32)), controls: &mut crate::control_motion::Frame<'_>) {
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

    pub(super) fn draw_editor_field<B: TextBackend>(&self, g: &mut Gfx<B>, slot: Rect, field: (&str, &str), control: ProfileFieldControl, focused: bool, id: Option<Field>) {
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

    pub(super) fn draw_profile_editor<B: TextBackend>(&self, g: &mut Gfx<B>, area: Rect, page: &crate::settings::SettingsPage, controls: &mut crate::control_motion::Frame<'_>) -> Option<Rect> {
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
}
