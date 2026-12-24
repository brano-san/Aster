use crate::pointer::Owner;
use crate::app::{App, Drag};
use crate::hover::{fill as hover_fill, opacity, TabHover};
use crate::input::HitArea;
use crate::busy::ProgressBar;
use crate::primary_selection::Field;
use crate::tab_motion::{StripFrame, TabGhost};
use aster_gfx::render::{Color, Rect};
use aster_gfx::text::{FontFamily, FontStyle, Gfx, TextBackend};
use aster_vt::ProgramState;
use std::time::Instant;
use super::{G_CLOSE, G_PLUS, spinner, draw_busy_spinner, draw_program_state, baseline, centered, tab_badge_style, draw_tab_badge};

const G_SETTINGS: &str = "\u{E713}";
const G_MIN: &str = "\u{E921}";
const G_MAX: &str = "\u{E922}";
const G_RESTORE: &str = "\u{E923}";

fn draw_waiting_ring(dl: &mut aster_gfx::render::DrawList, area: Rect, scale: f32, ink: Color) {
    if area.w.min(area.h) >= 8.0 * scale {
        spinner(dl, area, 0.0, scale, ink);
    }
}

impl App {
    pub(super) fn draw_tab_bar<B: TextBackend>(&mut self, g: &mut Gfx<B>, maximized: bool, now: Instant, indicators: crate::tab_frame::Indicators) {
        let s = self.ui();
        let theme = self.theme;
        let c = &self.chrome;
        let ui = FontStyle::new(FontFamily::Ui, (12.5 * s).round(), false);
        let icons = FontStyle::new(FontFamily::Icons, (10.0 * s).round(), false);
        let (mx, my) = self.layer_mouse(Owner::Base);
        let radius = (8.0 * s).round();
        let hot = if c.plus.contains(mx, my) {
            Some(TabHover::Plus)
        } else if c.more.contains(mx, my) {
            Some(TabHover::More)
        } else if c.tab_menu.contains(mx, my) {
            Some(TabHover::Menu)
        } else if c.settings.contains(mx, my) {
            Some(TabHover::Settings)
        } else {
            c.tabs.iter().zip(&self.tabs).find(|(slot, _)| slot.rect.contains(mx, my)).map(|(slot, tab)| {
                if slot.close.contains(mx, my) { TabHover::Close(tab.key) } else { TabHover::Tab(tab.key) }
            })
        };
        let window_hot = self.hit_test(mx, my);
        let window_hot = matches!(window_hot, HitArea::Minimize | HitArea::Maximize | HitArea::Close).then_some(window_hot);
        let animate = self.animations();
        self.motion |= self.hover_state.tabs.aim(hot, animate, now);
        self.motion |= self.hover_state.window.aim(window_hot, animate, now);
        let bar = if c.tab_bar == c.caption { Rect::new(c.tab_bar.x, c.tab_bar.y, c.min.x, c.tab_bar.h) } else { c.tab_bar };
        let mut targets = std::mem::take(&mut self.tab_strip.positions);
        targets.clear();
        targets.extend(self.tabs.iter().zip(&c.tabs).map(|(tab, slot)| (tab.key, slot.rect)));
        let active = self.tabs.get(self.active).map(|tab| tab.key);
        let drag = match self.drag {
            Drag::Tab { index, grab, moved: true, .. } => self.tabs.get(index).map(|tab| {
                let at = if c.vertical { my - grab.1 } else { mx - grab.0 };
                (index, tab.key, at)
            }),
            _ => None,
        };
        self.tab_strip.floating.clear();
        let (lift, moving) = self.tab_strip.drag_lift(drag.map(|_| !c.tab_bar.contains(mx, my)), animate, now);
        self.motion |= moving;
        self.motion |= self.tab_strip.settle(&targets, active, drag.map(|(_, key, at)| (key, at)), StripFrame {
            bar, vertical: c.vertical, plus: c.plus, menu: c.tab_menu, animate, now,
        });
        self.tab_strip.positions = targets;
        let strip_start = g.dl.instances.len();
        for (r, ghost) in self.tab_strip.ghosts(now) {
            if r.w > 0.0 && r.h > 0.0 {
                g.dl.set_clip(Some(r));
                self.draw_tab_mark(g, r, ghost.color);
                if ghost.pinned {
                    self.draw_pinned_tab(g, r, ui, ghost, false, None);
                } else {
                    let x = r.x + (12.0 * s).round();
                    let y = baseline(g, r, ui);
                    g.text(x, y, &ghost.label, ui, theme.text_dim, (r.right() - x).max(0.0));
                }
            }
        }
        let active_dragged = drag.is_some_and(|(i, _, _)| i == self.active);
        if let Some(r) = self.tab_strip.indicator(now).filter(|_| !active_dragged) {
            self.draw_active_tab(g, r, radius);
        }
        let drag_index = drag.map(|(i, _, _)| i);
        let mut dragged_instances = None;
        for i in (0..self.chrome.tabs.len()).filter(|&i| Some(i) != drag_index).chain(drag_index) {
            let slot = self.chrome.tabs[i].clone();
            let key = self.tabs[i].key;
            let Some(r) = self.tab_strip.rect(key, now) else { continue };
            let label = self.tab_strip.recycle_label(key);
            let paint = self.tab_ghost(i, label);
            if r.w <= 0.0 || r.h <= 0.0 {
                self.tab_strip.remember(key, paint);
                continue;
            }
            let r = match self.drag {
                Drag::Tab { index, grab, moved: true, .. } if index == i => crate::tab_motion::TabStrip::drag_rect(r, (mx, my), grab, lift),
                _ => r,
            };
            g.dl.set_clip(Some(r));
            let active = i == self.active;
            let hovered = slot.rect.contains(mx, my);
            let dragging = drag_index == Some(i);
            let tab_alpha = self.hover_state.tabs.alpha(TabHover::Tab(key), now) + self.hover_state.tabs.alpha(TabHover::Close(key), now);
            if dragging {
                dragged_instances = Some(g.dl.instances.len());
                if lift > 0.0 {
                    g.dl.set_clip(None);
                    g.dl.shadow(Rect::new(r.x, r.y + 3.0 * s, r.w, r.h), theme.shadow, radius, 10.0 * s);
                    g.dl.set_clip(Some(r));
                    g.dl.round_rect(r, theme.tab_active, radius);
                    g.dl.outline(r, theme.overlay_border, radius, s.max(1.0));
                } else {
                    self.draw_active_tab(g, r, radius);
                }
            } else if !active {
                if let Some(fill) = opacity(theme.tab_hover, tab_alpha) {
                    g.dl.round_rect(Rect::new(r.x + 2.0 * s, r.y + 2.0 * s, r.w - 4.0 * s, r.h - 6.0 * s), fill, (6.0 * s).round());
                }
                if !self.chrome.vertical && i + 1 != self.active && i + 1 < self.chrome.tabs.len() {
                    if let Some(fill) = opacity(theme.divider, 1.0 - tab_alpha) {
                        let lh = (16.0 * s).round();
                        g.dl.rect(Rect::new(r.right() - 1.0, r.y + ((r.h - lh) / 2.0).round(), (1.0 * s).max(1.0), lh), fill);
                    }
                }
            }
            self.draw_tab_mark(g, r, paint.color);
            let show_close = slot.close.w > 0.0 && (active || hovered);
            let close = Rect::new(slot.close.x + r.right() - slot.rect.right(), slot.close.y + r.y - slot.rect.y, slot.close.w, slot.close.h);
            let text_x = r.x + (12.0 * s).round();
            let text_end = if show_close { close.x - 4.0 * s } else { r.right() - 12.0 * s };
            let y = baseline(g, r, ui);
            let checking = matches!(self.tabs[i].command_watch, crate::close::CommandWatch::Polling { .. });
            let watched = self.tabs[i].output_watch.is_some();
            let frame = if active { indicators } else { self.tab_frame(i) };
            let state = frame.state;
            let locked = self.tabs[i].root.any_pane(|id| self.is_read_only(id));
            let lock = FontStyle::new(FontFamily::Icons, (13.0 * s).round(), false);
            match self.rename.as_ref().filter(|n| n.tab == i) {
                Some(edit) => {
                    let field = Rect::new(text_x - (5.0 * s).round(), r.y + (5.0 * s).round(), (text_end - text_x + 8.0 * s).max(0.0).round(), r.h - (10.0 * s).round());
                    g.dl.round_rect(field, theme.surface, (4.0 * s).round());
                    g.dl.outline(field, theme.accent, (4.0 * s).round(), (1.0 * s).round().max(1.0));
                    let w = self.field_text(g, Some(Field::Tab(i)), Rect::new(text_x, field.y, (text_end - text_x).max(0.0), field.h), &edit.text, y, ui);
                    let caret_h = (14.0 * s).round();
                    g.dl.rect(Rect::new(text_x + w + 1.0, field.y + ((field.h - caret_h) / 2.0).round(), (1.0 * s).round().max(1.0), caret_h), theme.accent);
                }
                None if paint.pinned && locked => centered(g, r, "\u{E72E}", lock, theme.accent),
                None if paint.pinned && state.is_some() => draw_program_state(&mut g.dl, &mut self.busy, state.unwrap(), r, s, theme.accent),
                None if paint.pinned && checking => draw_busy_spinner(&mut g.dl, &mut self.busy, r, s, theme.accent),
                None if paint.pinned && watched => draw_waiting_ring(&mut g.dl, r, s, theme.accent),
                None if paint.pinned => self.draw_pinned_tab(g, r, ui, &paint, active, if frame.needs_input { Some(Color::rgb(0xe0823d)) } else { frame.activity.then_some(theme.accent) }),
                None => {
                    let mut x = text_x;
                    if locked && text_end - x >= 14.0 * s {
                        centered(g, Rect::new(x, r.y, 14.0*s, r.h), "\u{E72E}", lock, theme.accent);
                        x += (19.0*s).round();
                    }
                    if let Some(state) = state.filter(|_| text_end - x >= 16.0 * s) {
                        draw_program_state(&mut g.dl, &mut self.busy, state, Rect::new(x, r.y, 14.0*s, r.h), s, theme.accent);
                        x += (20.0*s).round();
                    } else if (checking || watched) && text_end - x >= 16.0 * s {
                        let area = Rect::new(x, r.y, 14.0 * s, r.h);
                        if checking {
                            draw_busy_spinner(&mut g.dl, &mut self.busy, area, s, theme.accent);
                        } else {
                            draw_waiting_ring(&mut g.dl, area, s, theme.accent);
                        }
                        x += (20.0 * s).round();
                    }
                    let needs_input = frame.needs_input;
                    if (frame.activity || needs_input) && state != Some(ProgramState::Waiting) {
                        let d = (6.0 * s).round();
                        g.dl.circle(Rect::new(x, r.y + ((r.h - d) / 2.0).round(), d, d), if needs_input { Color::rgb(0xe0823d) } else { theme.accent });
                        x += d + (6.0 * s).round();
                    }
                    if let Some((label, tint)) = &paint.badge {
                        let style = tab_badge_style(s);
                        let w = (g.measure(label, style) + 6.0 * s).round();
                        let gap = (10.0 * s).round();
                        if x + w + gap + 13.0 * s <= text_end {
                            let badge = Rect::new(x, r.y + ((r.h - 16.0 * s) / 2.0).round(), w, (16.0 * s).round());
                            draw_tab_badge(g, badge, label, *tint, s);
                            x = badge.right() + gap;
                        }
                    }
                    let room = (text_end - x).max(0.0);
                    let suffix = self.panes.get(&self.tabs[i].focus).and_then(|p| p.status.program.as_deref());
                    let suffix_w = suffix.map_or(0.0, |name| (g.measure(name, ui) + 8.0 * s).min(room * 0.44));
                    let used = g.text(x, y, &paint.label, ui, if active { theme.text } else { theme.text_dim }, (room - suffix_w).max(0.0));
                    if let Some(name) = suffix { g.text(x + used + 6.0 * s, y, name, ui, theme.text_dim, (room - used - 6.0 * s).max(0.0)); }
                }
            }
            if let Some(progress) = frame.progress {
                use aster_vt::ProgressState;
                let track = Rect::new(r.x + (10.0 * s).round(), r.bottom() - (4.0 * s).round(), r.w - (20.0 * s).round(), (2.0 * s).round().max(1.0));
                let (fraction, ink) = match progress.state {
                    ProgressState::Normal => (f32::from(progress.percent) / 100.0, theme.accent),
                    ProgressState::Error => (1.0, theme.close_hover),
                    ProgressState::Paused => (f32::from(progress.percent) / 100.0, theme.text_dim),
                    ProgressState::Indeterminate => (1.0, theme.accent.alpha(0x80)),
                };
                let fraction = self.busy.progress(ProgressBar::Tab(self.tabs[i].key), fraction);
                g.dl.rect(track, theme.divider);
                g.dl.rect(Rect::new(track.x, track.y, (track.w * fraction).round(), track.h), ink);
            }
            let close_fill = hover_fill(&self.hover_state.tabs, TabHover::Close(key), now, theme.button_hover);
            if let Some(fill) = close_fill {
                g.dl.round_rect(close, fill, (4.0 * s).round());
            }
            if show_close || close_fill.is_some() {
                centered(g, close, G_CLOSE, FontStyle::new(FontFamily::Icons, (8.0 * s).round(), false), if active { theme.text } else { theme.text_dim });
            }
            self.tab_strip.remember(key, paint);
        }
        if lift > 0.0 {
            if let Some(start) = dragged_instances.take() {
                g.dl.fade(start, 1.0 - 0.14 * lift);
                self.tab_strip.floating.extend(g.dl.instances.drain(start..));
            }
        }
        g.dl.confine(strip_start, bar);
        let tabs_end = g.dl.instances.len();
        let c = &self.chrome;
        g.dl.set_clip(Some(c.tab_bar));
        let (plus, menu) = self.tab_strip.buttons(now);
        if let Some(fill) = hover_fill(&self.hover_state.tabs, TabHover::Plus, now, theme.button_hover) {
            g.dl.round_rect(plus, fill, (6.0 * s).round());
        }
        centered(g, plus, G_PLUS, icons, theme.text_dim);
        if c.more.w > 0.0 {
            let fill = if self.drag == Drag::MoreTabs && hot == Some(TabHover::More) { Some(theme.button_press) }
                else { hover_fill(&self.hover_state.tabs, TabHover::More, now, theme.button_hover) };
            if let Some(fill) = fill {
                g.dl.round_rect(c.more, fill, (6.0 * s).round());
            }
            centered(g, c.more, &format!("+{}", c.hidden), ui, theme.text_dim);
        }
        if let Some(color) = self.workspace_info.color.filter(|_| !self.workspaces.is_empty()) {
            let d = (6.0 * s).round();
            g.dl.circle(Rect::new(plus.right() - d - 2.0 * s, plus.y + 2.0 * s, d, d), Color::rgb(color));
        }
        if menu.w > 0.0 && menu.h > 0.0 {
            let fill = if self.drag == Drag::TabProfiles && hot == Some(TabHover::Menu) { Some(theme.button_press) }
                else { hover_fill(&self.hover_state.tabs, TabHover::Menu, now, theme.button_hover) };
            if let Some(fill) = fill {
                g.dl.round_rect(menu, fill, (6.0 * s).round());
            }
            g.dl.chevron((menu.x + menu.w / 2.0, menu.y + menu.h / 2.0), 8.0 * s, 90.0, 1.5 * s, theme.text_dim);
        }
        if let Some(start) = dragged_instances {
            g.dl.instances[start..].rotate_left(tabs_end - start);
        }
        if c.settings.w > 0.0 && c.settings.h > 0.0 {
            let pressed = self.drag == Drag::SettingsButton && hot == Some(TabHover::Settings);
            let fill = if pressed { Some(theme.button_press) }
                else { hover_fill(&self.hover_state.tabs, TabHover::Settings, now, theme.button_hover) };
            if let Some(fill) = fill {
                g.dl.round_rect(c.settings, fill, (6.0 * s).round());
            }
            let gear = FontStyle::new(FontFamily::Icons, (16.0 * s).round(), false);
            centered(g, c.settings, G_SETTINGS, gear, theme.text);
        }
        if c.caption.h <= 0.0 { g.dl.set_clip(None); return; }
        g.dl.set_clip(Some(c.caption));
        for (r, glyph, area) in [(c.min, G_MIN, HitArea::Minimize), (c.max, if maximized { G_RESTORE } else { G_MAX }, HitArea::Maximize), (c.close, G_CLOSE, HitArea::Close)] {
            let pressed = self.drag == Drag::Button(area);
            let close = area == HitArea::Close;
            let hot_ink = if close { theme.close_hover } else { theme.button_hover };
            let fill = if pressed { Some(if close { theme.close_hover } else { theme.button_press }) }
                else { hover_fill(&self.hover_state.window, area, now, hot_ink) };
            if let Some(fill) = fill {
                g.dl.rect(r, fill);
            }
            let ink = if close && (window_hot == Some(area) || pressed) { Color::rgb(0xFFFFFF) } else { theme.text };
            centered(g, r, glyph, icons, ink);
        }
        g.dl.set_clip(None);
    }

    fn draw_active_tab<B: TextBackend>(&self, g: &mut Gfx<B>, r: Rect, radius: f32) {
        g.dl.set_clip(Some(r));
        let shape = match self.config.appearance.tab_bar_position {
            crate::config::TabBarPosition::Top => Rect::new(r.x, r.y, r.w, r.h + radius),
            crate::config::TabBarPosition::Bottom => Rect::new(r.x, r.y - radius, r.w, r.h + radius),
            _ => r.inset(0.0, (2.0 * self.ui()).round()),
        };
        g.dl.round_rect(shape, self.theme.tab_active, radius);
    }

    fn draw_tab_mark<B: TextBackend>(&self, g: &mut Gfx<B>, r: Rect, color: Option<Color>) {
        let s = self.ui();
        let inset = (10.0 * s).round();
        if let Some(ink) = color.filter(|_| r.w > 2.0 * inset) {
            g.dl.round_rect(Rect::new(r.x + inset, r.y + (3.0 * s).round(), r.w - 2.0 * inset, (3.0 * s).round().max(2.0)), ink, (1.5 * s).round());
        }
    }

    fn tab_ghost(&self, index: usize, mut label: String) -> TabGhost {
        let pinned = self.tabs[index].pinned;
        let badge = self.tab_badge(index);
        self.write_tab_label(index, &mut label);
        if pinned && badge.is_none() && label.is_empty() {
            self.write_tab_title(&self.tabs[index], &mut label);
        }
        TabGhost { label, color: self.tab_color(index), badge, pinned }
    }

    fn draw_pinned_tab<B: TextBackend>(&self, g: &mut Gfx<B>, r: Rect, ui: FontStyle, tab: &TabGhost, active: bool, activity: Option<Color>) {
        let s = self.ui();
        let number = &tab.label;
        let ink = if active { self.theme.text } else { self.theme.text_dim };
        let mut dot = (r.right() - 8.0 * s, r.y + 7.0 * s);
        if let Some((label, tint)) = &tab.badge {
            let number_w = g.measure(number, ui);
            let gap = if number.is_empty() { 0.0 } else { (3.0 * s).round() };
            let badge_w = (g.measure(label, tab_badge_style(s)) + 6.0 * s).round().min((r.w - number_w - gap).max(0.0));
            let x = (r.x + (r.w - number_w - gap - badge_w) / 2.0).round();
            let badge = Rect::new(x + number_w + gap, r.y + ((r.h - 16.0 * s) / 2.0).round(), badge_w, (16.0 * s).round());
            let y = baseline(g, r, ui);
            g.text(x, y, number, ui, ink, number_w + 1.0);
            draw_tab_badge(g, badge, label, *tint, s);
            dot = (badge.right(), badge.y);
        } else {
            let y = baseline(g, r, ui);
            let width = (r.w - 8.0 * s).max(0.0);
            let w = g.measure(number, ui).min(width);
            g.text((r.x + (r.w - w) / 2.0).round(), y, number, ui, ink, width);
        }
        if let Some(color) = activity {
            let diameter = (6.0 * s).round();
            g.dl.circle(Rect::new(dot.0 - diameter / 2.0, dot.1 - diameter / 2.0, diameter, diameter), color);
        }
    }

    fn tab_badge(&self, index: usize) -> Option<(std::borrow::Cow<'static, str>, u32)> {
        if !self.config.appearance.tab_icon {
            return None;
        }
        self.panes.get(&self.tabs[index].focus).map(|pane| crate::picker::badge(&pane.profile))
    }

    pub(super) fn draw_table_chip<B: TextBackend>(&self, g: &mut Gfx<B>, area: Rect) {
        let Some(table) = &self.key_table else { return };
        let s = self.ui();
        if area.w < 18.0 * s || area.h < 10.0 * s { return; }
        let h = (19.0 * s).min(area.h);
        let chip = Rect::new(area.x + 2.0 * s, area.y + (area.h - h) / 2.0, area.w - 4.0 * s, h);
        g.dl.round_rect(chip, self.theme.surface, 4.0 * s);
        g.dl.outline(chip, self.theme.accent, 4.0 * s, s.round().max(1.0));
        let style = FontStyle::new(FontFamily::Ui, 11.5 * s, false);
        let width = (chip.w - 8.0 * s).max(0.0);
        let x = chip.x + ((chip.w - g.measure(&table.name, style).min(width)) / 2.0).round();
        let y = baseline(g, chip, style);
        g.text(x, y, &table.name, style, self.theme.text, width);
    }

    pub(super) fn draw_mru<B: TextBackend>(&self, g: &mut Gfx<B>) {
        let Some((order, selected)) = self.mru.selection() else { return };
        let s = self.ui();
        let (w, h) = self.size;
        let row_h = (30.0 * s).round().max(1.0);
        let pad = (6.0 * s).round();
        let count = order.len().min(8).min(((h - 4.0 * pad) / row_h) as usize);
        if count == 0 || w < 6.0 * pad {
            return;
        }
        let first = selected.saturating_sub(count / 2).min(order.len() - count);
        let width = (320.0 * s).round().min(w - 2.0 * pad);
        let height = count as f32 * row_h + 2.0 * pad;
        let frame = Rect::new(((w - width) / 2.0).round(), ((h - height) / 2.0).round(), width, height);
        let radius = (8.0 * s).round();
        let theme = self.theme;
        g.dl.shadow(Rect::new(frame.x, frame.y + 4.0 * s, width, height), theme.shadow, radius, (14.0 * s).round());
        g.dl.round_rect(frame, theme.overlay, radius);
        g.dl.outline(frame, theme.overlay_border, radius, (1.0 * s).round().max(1.0));
        let ui = FontStyle::new(FontFamily::Ui, (13.0 * s).round(), false);
        for (i, key) in order[first..first + count].iter().enumerate() {
            let Some(tab) = self.tabs.iter().position(|tab| tab.key == *key) else { continue };
            let row = Rect::new(frame.x + pad, frame.y + pad + row_h * i as f32, width - 2.0 * pad, row_h);
            if first + i == selected {
                g.dl.round_rect(row, theme.accent.alpha(0x38), (4.0 * s).round());
            }
            let y = baseline(g, row, ui);
            g.text(row.x + pad, y, &self.tab_title(tab), ui, theme.text, row.w - 2.0 * pad);
        }
    }
}
