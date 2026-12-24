use crate::pointer::Owner;
use crate::app::{App, Drag};
use crate::hover::fill as hover_fill;
use crate::i18n::{t, tf};
use crate::theme::color;
use aster_gfx::render::{Color, Rect};
use aster_gfx::text::{FontFamily, FontStyle, Gfx, TextBackend};
use std::time::Instant;
use super::{baseline, wrapped_info, centered, draw_tab_badge};

impl App {
    pub(super) fn draw_sliding_sidebar<B: TextBackend>(&mut self, g: &mut Gfx<B>, width: f32, now: Instant, controls: &mut crate::control_motion::Frame<'_>) {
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

    pub(super) fn draw_workspace_panel<B: TextBackend>(&self, g: &mut Gfx<B>) {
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

    pub(super) fn draw_snippets<B: TextBackend>(&self, g: &mut Gfx<B>) {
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

    pub(super) fn draw_profile_group_mark<B: TextBackend>(&self, g: &mut Gfx<B>, rect: Rect, x: f32, group: &crate::profile::ProfileGroup, font: FontStyle) -> f32 {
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
}
