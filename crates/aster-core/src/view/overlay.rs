use crate::pointer::Owner;
use crate::app::App;
use crate::hover::fill as hover_fill;
use crate::i18n::{t, tf};
use crate::overlay::{Overlay, OverlayKind, VISIBLE};
use crate::layers::Layer;
use crate::motion::POP;
use crate::primary_selection::Field;
use crate::theme::{badge_ink, color, SELECTED_ROW};
use aster_gfx::render::{Color, Rect};
use aster_gfx::text::{FontFamily, FontStyle, Gfx, TextBackend};
use std::time::Instant;
use super::{baseline, centered};

pub struct OverlayGeometry {
    pub frame: Rect,
    pub input: Rect,
    pub list: Rect,
    pub items: Vec<(usize, Rect)>,
    pub headers: Vec<(String, Rect)>,
    pub dividers: Vec<Rect>,
}

pub fn overlay_geometry(app: &App, o: &Overlay) -> OverlayGeometry {
    if o.kind.scrolls_smoothly() {
        let layout = crate::overlay_list::OverlayList::cached(app.chrome.content, app.ui(), o, o.tab_anchor(app.chrome.tab_menu));
        return layout.geometry(layout.target(o));
    }
    let s = app.ui();
    let content = app.chrome.content;
    let profiles = o.kind.is_profile_picker();
    let width = (if profiles { 520.0 } else { 560.0 } * s).min((content.w - 32.0 * s).max(200.0 * s)).min(content.w).round();
    let x = (content.x + (content.w - width) / 2.0).round();
    let y = content.y + (10.0 * s).round();
    let input_h = (if profiles { 44.0 } else { 40.0 } * s).round();
    let item_h = (if profiles { 34.0 } else { 30.0 } * s).round();
    let header_h = (30.0 * s).round();
    let pad = (6.0 * s).round();
    let n = o.shown.len().min(VISIBLE);
    let input = Rect::new(x, y, width, input_h);
    let mut cursor = y + input_h + pad;
    let mut items = Vec::new();
    let mut headers = Vec::new();
    let mut dividers = Vec::new();
    for k in 0..n {
        let position = o.scroll + k;
        if let Some(title) = o.header_before(position) {
            headers.push((title.to_owned(), Rect::new(x + pad, cursor, width - 2.0 * pad, header_h)));
            cursor += header_h;
        } else if k > 0 && o.items[o.shown[position].0].group.is_empty() && !o.items[o.shown[position - 1].0].group.is_empty() {
            let gap = (12.0 * s).round();
            dividers.push(Rect::new(x + pad, cursor + (gap / 2.0).round(), width - 2.0 * pad, (1.0 * s).round().max(1.0)));
            cursor += gap;
        }
        items.push((position, Rect::new(x + pad, cursor, width - 2.0 * pad, item_h)));
        cursor += item_h;
    }
    if n == 0 {
        cursor += item_h;
    }
    let frame = Rect::new(x, y, width, cursor + pad - y);
    let list = Rect::new(x, input.bottom(), width, (frame.bottom() - input.bottom()).max(0.0));
    OverlayGeometry { frame, input, list, items, headers, dividers }
}

pub(crate) fn output_filter_buttons(input: Rect, scale: f32) -> [Rect; 2] {
    let w = (90.0 * scale).min(input.w * 0.21);
    let pad = 4.0 * scale;
    std::array::from_fn(|i| Rect::new(input.right() - (2 - i) as f32 * (w + pad), input.y + pad, w, input.h - 2.0 * pad))
}

pub(crate) fn presented_overlay(app: &App, o: &Overlay) -> OverlayGeometry {
    if o.kind.scrolls_smoothly() {
        let layout = crate::overlay_list::OverlayList::cached(app.chrome.content, app.ui(), o, o.tab_anchor(app.chrome.tab_menu));
        layout.geometry(app.list_motion.overlay.presented(layout.target(o), layout.max))
    } else { overlay_geometry(app, o) }
}

pub fn overlay_hit(app: &App, o: &Overlay, x: f32, y: f32) -> Option<Option<usize>> {
    let geo = presented_overlay(app, o);
    if !geo.frame.contains(x, y) {
        return None;
    }
    Some(overlay_row_at(&geo, (x, y)).filter(|&(i, r)| {
        let item = &o.items[o.shown[i].0];
        !matches!(o.kind, OverlayKind::SshPorts(_)) || item.badge.is_empty() || crate::ssh_toolbar::forward_action_rect(r, app.ui()).contains(x, y)
    }).map(|(i, _)| i))
}

fn overlay_row_at(geo: &OverlayGeometry, (x, y): (f32, f32)) -> Option<(usize, Rect)> {
    if !geo.list.contains(x, y) { return None; }
    geo.items.iter().find(|(_, r)| r.contains(x, y)).copied()
}

impl App {
    pub(super) fn draw_overlay<B: TextBackend>(&mut self, g: &mut Gfx<B>, now: Instant) {
        let layer = Layer::Overlay;
        let overlay = self.overlay.as_ref();
        let from = self.layers.start(&mut g.dl, layer, overlay.map(|overlay| overlay.opened_at), POP);
        let Some(o) = overlay else {
            self.hover_state.overlay = Default::default();
            return;
        };
        let animate = self.animations();
        let (geo, hover) = if o.kind.scrolls_smoothly() {
            let layout = crate::overlay_list::OverlayList::cached(self.chrome.content, self.ui(), o, o.tab_anchor(self.chrome.tab_menu));
            let target = layout.target(o);
            let scroll = self.list_motion.overlay.sample(target, layout.max, animate && o.scroll_offset.is_some(), now, &mut self.motion);
            let hover = layout.hit_row(scroll, self.layer_mouse(Owner::Overlay));
            (layout.geometry(scroll), hover)
        } else {
            let geo = overlay_geometry(self, o);
            let hover = overlay_row_at(&geo, self.layer_mouse(Owner::Overlay)).map(|(i, _)| i);
            (geo, hover)
        };
        let hot = hover.map(|i| o.shown[i].0);
        self.motion |= self.hover_state.overlay.aim(hot, animate, now);
        self.draw_overlay_content(g, o, &geo, now);
        self.layers.pop(&mut g.dl, layer, from, geo.frame, 0, POP);
    }

    fn draw_overlay_content<B: TextBackend>(&self, g: &mut Gfx<B>, o: &Overlay, geo: &OverlayGeometry, now: Instant) {
        let (mx, my) = self.layer_mouse(Owner::Overlay);
        let s = self.ui();
        let theme = self.theme;
        let radius = (8.0 * s).round();
        g.dl.shadow(Rect::new(geo.frame.x, geo.frame.y + 6.0 * s, geo.frame.w, geo.frame.h), theme.shadow, radius, (18.0 * s).round());
        g.dl.round_rect(geo.frame, theme.overlay, radius);
        g.dl.outline(geo.frame, theme.overlay_border, radius, (1.0 * s).round().max(1.0));
        let ui = FontStyle::new(FontFamily::Ui, (13.5 * s).round(), false);
        let small = FontStyle::new(FontFamily::Ui, (11.5 * s).round(), false);
        let tx = geo.input.x + (14.0 * s).round();
        let y = baseline(g, geo.input, ui);
        let mut available = geo.input.w - 28.0 * s;
        if matches!(o.kind, OverlayKind::CommandOutput(..)) {
            let buttons = output_filter_buttons(geo.input, s);
            available = (buttons[0].x - tx - 4.0 * s).max(0.0);
            let filter = self.session_search.filter;
            let context = tf("Context: {n}", &[("n", &filter.context.to_string())]);
            for (r, label, active) in [(buttons[0], t("Invert"), filter.invert), (buttons[1], context.as_str(), filter.context > 0)] {
                g.dl.outline(r, if active { theme.accent } else { theme.overlay_border }, 4.0 * s, s.max(1.0));
                centered(g, r, label, small, if active { theme.accent } else { theme.text_dim });
            }
        }
        if o.query.is_empty() && self.preedit.is_empty() {
            g.text(tx, y, o.placeholder(), ui, theme.text_dim, available);
        }
        let w = self.field_text(g, o.accepts_input().then_some(Field::Palette(o.kind)), Rect::new(tx, geo.input.y, available, geo.input.h), &o.query, y, ui);
        let caret_h = (18.0 * s).round();
        g.dl.rect(Rect::new(tx + w + 1.0, geo.input.y + ((geo.input.h - caret_h) / 2.0).round(), (1.0 * s).round().max(1.0), caret_h), theme.accent);
        g.dl.rect(Rect::new(geo.frame.x, geo.input.bottom(), geo.frame.w, (1.0 * s).round().max(1.0)), theme.overlay_border);
        if o.shown.is_empty() {
            let r = Rect::new(geo.frame.x, geo.input.bottom(), geo.frame.w, geo.frame.bottom() - geo.input.bottom());
            let message = match o.kind {
                OverlayKind::WorkspaceName { .. } => t("Choose a unique workspace name"),
                OverlayKind::SnippetName => t("Enter a snippet name"),
                OverlayKind::AllWindowsSnapshotName | OverlayKind::SnapshotName => t("An existing snapshot with this name is replaced"),
                OverlayKind::SerialPort(_) if o.items.is_empty() => t("Searching for serial ports…"),
                OverlayKind::SerialSpeed(_) => t("Enter a speed from 50 to 4000000 baud"),
                OverlayKind::SshPorts(pane) if !self.ssh_forwards.get(&pane).is_some_and(|items| !items.is_empty()) => t("No SSH port forwards"),
                OverlayKind::FindFile(_) => o.finder.as_ref().map_or_else(|| t("Searching files…"), |f| f.status.as_str()),
                kind if kind.searches_output() => self.session_search_status(),
                OverlayKind::CommandHistory(_) => t("No completed commands in this pane"),
                _ => t("No matches"),
            };
            centered(g, r, message, ui, theme.text_dim);
            return;
        }
        g.dl.set_clip(Some(geo.list));
        let bold = FontStyle::new(FontFamily::Ui, (12.0 * s).round(), true);
        for (title, r) in &geo.headers {
            let y = baseline(g, *r, bold);
            g.text(r.x + (10.0 * s).round(), y, title, bold, theme.text_dim, r.w);
        }
        for r in &geo.dividers {
            g.dl.rect(*r, theme.overlay_border);
        }
        let profiles = o.kind.is_profile_picker();
        for (i, r) in &geo.items {
            let (item, ranges) = &o.shown[*i];
            let pick = &o.items[*item];
            let chosen = *i == o.selected;
            if chosen {
                g.dl.round_rect(*r, theme.accent.alpha(SELECTED_ROW), (5.0 * s).round());
            } else if let Some(fill) = hover_fill(&self.hover_state.overlay, *item, now, theme.button_hover) {
                g.dl.round_rect(*r, fill, (5.0 * s).round());
            }
            if o.kind.has_detail_rows() {
                let inner = r.inset((10.0 * s).round(), (4.0 * s).round());
                let top = Rect::new(inner.x, inner.y, inner.w, (inner.h * 0.54).round());
                let bottom = Rect::new(inner.x, top.bottom(), inner.w, inner.bottom() - top.bottom());
                let label_y = baseline(g, top, ui);
                let hint_y = baseline(g, bottom, small);
                let highlight = ranges.first().filter(|_| matches!(o.kind, OverlayKind::CommandOutput(..)));
                if let Some(range) = highlight {
                    let before = g.text(top.x, label_y, &pick.label[..range.start], ui, theme.text, top.w);
                    let matched = g.text(top.x + before, label_y, &pick.label[range.clone()], ui, theme.accent_ink(chosen), (top.w - before).max(0.0));
                    g.text(top.x + before + matched, label_y, &pick.label[range.end..], ui, theme.text, (top.w - before - matched).max(0.0));
                } else {
                    g.text(top.x, label_y, pick.display_label(), ui, theme.text, top.w);
                }
                let shortcut = if chosen {
                    match o.kind {
                        OverlayKind::CommandHistory(_) => Some(t("Enter search · Ctrl-C copy · Ctrl-B bookmark · Ctrl-E Markdown · Ctrl-O open in tab · Ctrl-Shift-O split")),
                        OverlayKind::CommandOutput(..) => Some(t("Enter to jump · Ctrl-C to copy match")),
                        OverlayKind::SavedCommands(_) => Some(t("Enter paste · Shift-Enter run · Ctrl-Enter copy")),
                        _ => None,
                    }
                } else { None };
                if let Some(shortcut) = shortcut {
                    if pick.hint.is_empty() {
                        g.text(bottom.x, hint_y, shortcut, small, theme.text_dim_selected, bottom.w);
                    } else {
                        let shortcut_w = g.measure(shortcut, small).min(bottom.w * 0.62);
                        let hint_w = (bottom.w - shortcut_w - 8.0 * s).max(0.0);
                        g.text(bottom.x, hint_y, &pick.hint, small, theme.text_dim_selected, hint_w);
                        g.text(bottom.right() - shortcut_w, hint_y, shortcut, small, theme.text_dim_selected, shortcut_w);
                    }
                } else {
                    g.text(bottom.x, hint_y, &pick.hint, small, theme.hint(chosen), bottom.w);
                }
                continue;
            }
            let first_line = if pick.note.is_empty() { *r } else {
                let top = Rect::new(r.x, r.y, r.w, (r.h - 15.0 * s).max(0.0));
                let note = Rect::new(r.x + 10.0 * s, top.bottom(), (r.w - 20.0 * s).max(0.0), r.bottom() - top.bottom());
                let y = baseline(g, note, small);
                g.text(note.x, y, &pick.note, small, theme.hint(chosen), note.w);
                top
            };
            let y = baseline(g, first_line, ui);
            let mut x = r.x + (10.0 * s).round();
            if profiles {
                let side = (22.0 * s).round();
                let mark = Rect::new(x, r.y + ((r.h - side) / 2.0).round(), side, side);
                match pick.tint {
                    Some(rgb) => {
                        g.dl.round_rect(mark, Color::rgb(rgb), (5.0 * s).round());
                        let size = if pick.badge.chars().count() > 2 { 8.5 } else { 10.0 };
                        centered(g, mark, &pick.badge, FontStyle::new(FontFamily::Ui, (size * s).round(), true), badge_ink(rgb));
                    }
                    None => centered(g, mark, &pick.badge, FontStyle::new(FontFamily::Ui, (13.0 * s).round(), false), theme.hint(chosen)),
                }
                x = mark.right() + (10.0 * s).round();
            }
            if matches!(o.kind, OverlayKind::Workspaces | OverlayKind::DeleteWorkspace) {
                let d = (8.0 * s).round();
                let color = pick.tint.map(Color::rgb).unwrap_or(theme.hint(chosen));
                g.dl.circle(Rect::new(x, r.y + ((r.h - d) / 2.0).round(), d, d), color);
                x += d + (8.0 * s).round();
                if !pick.badge.is_empty() {
                    let d = (5.0 * s).round();
                    g.dl.circle(Rect::new(x, r.y + ((r.h - d) / 2.0).round(), d, d), theme.accent);
                    x += d + (6.0 * s).round();
                }
            }
            let mut right = r.right() - (10.0 * s).round();
            let import_check = o.terminal_import.as_ref().and_then(|preview| pick.value.parse::<usize>().ok().and_then(|i| preview.entries.get(i))).map(|entry| entry.checked);
            if import_check.is_some() || matches!(o.kind, OverlayKind::TransferCollision(_)) && pick.value == "all" {
                let side = (16.0 * s).round().min(r.h);
                let check = Rect::new(x, r.y + ((r.h - side) / 2.0).round(), side, side);
                let checked = import_check.unwrap_or(pick.badge == "☑");
                g.dl.outline(check, if checked { theme.accent } else { theme.hint(chosen) }, 3.0 * s, s.round().max(1.0));
                if checked { centered(g, check, "✓", ui, theme.accent_ink(chosen)); }
                x = check.right() + 8.0 * s;
            }
            if let Some(entry) = o.scheme_import.as_ref().and_then(|preview| item.checked_sub(1).and_then(|i| preview.entries.get(i))) {
                let side = (16.0 * s).round().min(r.h);
                let check = Rect::new(x, r.y + ((r.h - side) / 2.0).round(), side, side);
                g.dl.outline(check, if entry.checked { theme.accent } else { theme.hint(chosen) }, 3.0 * s, s.round().max(1.0));
                if entry.checked { centered(g, check, "✓", ui, theme.accent_ink(chosen)); }
                x = check.right() + 8.0 * s;
                let width = ((right - x) * 0.44).clamp(0.0, 180.0 * s);
                let rect = Rect::new(right - width, r.y + 2.0 * s, width, (r.h - 4.0 * s).max(0.0));
                let palette = entry.palette;
                self.draw_scheme_swatches(g, rect, small, (color(palette.background), color(palette.foreground), palette.ansi.map(color)));
                right = rect.x - 8.0 * s;
            }
            if profiles && chosen {
                let label = t("Enter →");
                let tag = FontStyle::new(FontFamily::Ui, (10.0 * s).round(), true);
                let tw = g.measure(label, tag) + (12.0 * s).round();
                let tag_rect = Rect::new(right - tw, r.y + ((r.h - 18.0 * s) / 2.0).round(), tw.round(), (18.0 * s).round());
                g.dl.round_rect(tag_rect, theme.surface, (4.0 * s).round());
                g.dl.outline(tag_rect, theme.overlay_border, (4.0 * s).round(), (1.0 * s).round().max(1.0));
                centered(g, tag_rect, label, tag, theme.text);
                right = tag_rect.x - (8.0 * s).round();
            }
            if profiles && pick.default_profile {
                let label = t("default");
                let w = g.measure(label, small);
                if right - x > w + 35.0 * s {
                    let y = baseline(g, *r, small);
                    g.text(right - w, y, label, small, theme.hint(chosen), w + 1.0);
                    right -= w + 8.0 * s;
                }
            }
            let port_action = matches!(o.kind, OverlayKind::SshPorts(_)) && !pick.badge.is_empty();
            if port_action {
                let action = crate::ssh_toolbar::forward_action_rect(*r, s);
                g.dl.round_rect(action, if action.contains(mx, my) { theme.button_hover } else { theme.surface }, 4.0 * s);
                g.dl.outline(action, theme.overlay_border, 4.0 * s, s.round().max(1.0));
                centered(g, action, &pick.badge, small, theme.text);
                right = action.x - 8.0 * s;
            }
            let trailing_hint = (!profiles && !port_action && !pick.hint.is_empty() && pick.hint != pick.label).then(|| {
                let room = (right - x).max(0.0);
                let least = room * if import_check.is_some() { 0.60 } else { 0.42 };
                g.measure(&pick.hint, small).min(least.max(room - g.measure(&pick.label, ui) - 8.0 * s))
            });
            let label_room = if let Some(hint) = trailing_hint {
                (right - x - hint - 8.0 * s).max(0.0)
            } else if port_action && !pick.hint.is_empty() {
                ((right - x) * 0.52).max(0.0)
            } else {
                (right - x).max(0.0)
            };
            let label_w = g.measure(&pick.label, ui).min(label_room);
            g.text(x, y, &pick.label, ui, if pick.disabled { theme.hint(chosen) } else { theme.text }, label_room);
            if !pick.hint.is_empty() && pick.hint != pick.label {
                let hy = baseline(g, first_line, small);
                if profiles {
                    let hx = x + label_w + (10.0 * s).round();
                    if right - hx > 24.0 * s {
                        g.text(hx, hy, &pick.hint, small, theme.hint(chosen), right - hx);
                    }
                } else if port_action {
                    let hx = x + label_w + 9.0 * s;
                    g.text(hx, hy, &pick.hint, small, theme.hint(chosen), (right - hx).max(0.0));
                } else if let Some(hint_w) = trailing_hint {
                    g.text(right - hint_w, hy, &pick.hint, small, theme.hint(chosen), hint_w + 1.0);
                }
            }
        }
        g.dl.set_clip(None);
    }
}
