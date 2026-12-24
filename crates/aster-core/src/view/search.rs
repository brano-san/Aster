use crate::pointer::Owner;
use crate::app::App;
use crate::i18n::t;
use crate::panes::PaneId;
use crate::primary_selection::Field;
use aster_gfx::render::{Color, Rect};
use aster_gfx::text::{FontFamily, FontStyle, Gfx, TextBackend};
use std::time::Instant;
use super::{G_CLOSE, rgb, baseline, wrapped_info, centered};

impl App {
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

    pub(super) fn draw_sliding_search<B: TextBackend>(&mut self, g: &mut Gfx<B>, now: Instant) {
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

    pub(super) fn draw_search_fault<B: TextBackend>(&self, g: &mut Gfx<B>) {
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
}
