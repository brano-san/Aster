use crate::config::{LinkModifier, RightClick};
use crate::input::{CursorIcon, HitArea, Key, Mods, MouseButton};
use crate::keymap::{Action, Chord};
use crate::keys::{encode_mouse, MouseAction};
use crate::overlay::OverlayKind;
use crate::panes::{Axis, PaneId};
use crate::settings::Scrollbar;
use crate::view;
use aster_gfx::render::Rect;
use aster_vt::{Scroll, SelectionType, Size, TermMode, Terminal};
use std::time::{Duration, Instant};
use super::{Effect, Drag, App, HoverLink};

impl App {
    pub(crate) fn pane_at(&self, x: f32, y: f32) -> Option<(PaneId, Rect)> {
        self.layout.panes.iter().rev().find(|(_, r)| r.contains(x, y)).copied()
    }

    fn terminal_scrollbar_track(&self, rect: Rect) -> Rect {
        let s = self.ui();
        let inset = (2.0 * s).round();
        let width = (10.0 * s).round().min((rect.w - inset).max(0.0));
        let track = rect.inset(0.0, (4.0 * s).round());
        Rect::new(track.right() - inset - width, track.y, width, track.h)
    }

    pub(crate) fn terminal_scrollbar(&self, rect: Rect, terminal: &Terminal) -> Option<Scrollbar> {
        let s = self.ui();
        let track = self.terminal_scrollbar_track(rect);
        let width = (4.0 * s).round();
        if track.w < width { return None; }
        Scrollbar::for_viewport(track, width, (24.0 * s).round(), terminal.size().rows as f32, terminal.history() as f32)
    }

    fn terminal_scrollbar_at(&self, x: f32, y: f32) -> Option<(PaneId, Scrollbar, f32)> {
        let (pane, rect) = self.pane_at(x, y)?;
        let rect = self.pane_terminal_rect(pane, rect);
        if !self.terminal_scrollbar_track(rect).contains(x, y)
            || self.search.as_ref().is_some_and(|bar| bar.pane == pane && bar.count > 0 && !bar.error)
        {
            return None;
        }
        let terminal = self.panes.get(&pane)?.terminal.lock();
        let bar = self.terminal_scrollbar(rect, &terminal)?;
        let scroll = terminal.history().saturating_sub(terminal.display_offset()) as f32;
        Some((pane, bar, scroll))
    }

    fn start_terminal_scrollbar_drag(&mut self, x: f32, y: f32) -> bool {
        let Some((pane, bar, scroll)) = self.terminal_scrollbar_at(x, y) else { return false };
        let thumb = bar.thumb(scroll);
        let in_thumb = (thumb.y..thumb.bottom()).contains(&y);
        let grab = if in_thumb { y - bar.thumb_top(scroll) } else { thumb.h / 2.0 };
        self.drag = Drag::TerminalScrollbar { pane, grab };
        self.hover_link = None;
        self.dirty = true;
        if !in_thumb { self.drag_terminal_scrollbar(pane, grab, y); }
        true
    }

    pub(super) fn drag_terminal_scrollbar(&mut self, pane: PaneId, grab: f32, y: f32) {
        let Some((_, rect)) = self.layout.panes.iter().find(|(id, _)| *id == pane) else { return };
        let Some(state) = self.panes.get(&pane) else { return };
        let mut terminal = state.terminal.lock();
        let Some(bar) = self.terminal_scrollbar(self.pane_terminal_rect(pane, *rect), &terminal) else { return };
        let next = terminal.history().saturating_sub(bar.scroll_at(y, grab).round() as usize);
        let current = terminal.display_offset();
        if next != current {
            terminal.scroll(Scroll::Delta(next as i32 - current as i32));
            self.dirty = true;
        }
    }

    pub(crate) fn cell_at(&self, pane: PaneId, rect: Rect, x: f32, y: f32) -> (usize, usize, aster_vt::Side) {
        let Some(m) = self.metrics else { return (0, 0, aster_vt::Side::Left) };
        let inner = view::pane_inner_with(self.pane_terminal_rect(pane, rect), self.ui(), &self.config.terminal);
        let size = self.panes.get(&pane).map(|p| p.size).unwrap_or(Size::new(1, 1));
        let fx = ((x - inner.x) / m.w).max(0.0);
        let col = (fx as usize).min(size.cols - 1);
        let line = (((y - inner.y) / m.h).max(0.0) as usize).min(size.rows - 1);
        let side = if fx.fract() < 0.5 { aster_vt::Side::Left } else { aster_vt::Side::Right };
        (line, col, side)
    }

    pub(crate) fn end_drag(&mut self) {
        match std::mem::replace(&mut self.drag, Drag::None) {
            Drag::Report { pane, button } => {
                let (x, y) = self.mouse;
                if let Some(rect) = self.layout.panes.iter().find(|(id, _)| *id == pane).map(|(_, r)| *r) {
                    self.report(pane, rect, MouseAction::Release(button), x, y, Mods::NONE);
                }
            }
            Drag::SidebarResize { width } => self.save_sidebar_width(width),
            _ => {}
        }
    }

    pub(crate) fn report(&mut self, pane: PaneId, rect: Rect, action: MouseAction, x: f32, y: f32, mods: Mods) -> bool {
        let Some(p) = self.panes.get(&pane) else { return false };
        let mode = p.terminal.lock().mode();
        if !mode.intersects(TermMode::MOUSE_MODE) || (matches!(action, MouseAction::Motion(None)) && self.pane_header(pane, rect).contains(x, y)) {
            return false;
        }
        let (line, col, _) = self.cell_at(pane, rect, x, y);
        if let Some(bytes) = encode_mouse(action, col, line, mods, mode) {
            self.effects.push(Effect::Write { pane, origin: None, bytes });
        }
        true
    }

    pub(super) fn hide_pointer(&mut self, hide: bool) {
        let hidden = hide && self.config.mouse.hide_while_typing && self.focused && self.drag == Drag::None;
        if hidden != self.pointer_hidden {
            self.pointer_hidden = hidden;
            self.effects.push(Effect::Cursor(if hidden { CursorIcon::Hidden } else { self.cursor_icon }));
        }
    }

    pub(crate) fn set_cursor(&mut self, c: CursorIcon) {
        if self.cursor_icon != c {
            self.cursor_icon = c;
            if !self.pointer_hidden { self.effects.push(Effect::Cursor(c)); }
        }
    }

    pub(crate) fn splitter_at(&self, x: f32, y: f32) -> Option<&crate::panes::Splitter> {
        if self.focused_pane().is_some_and(|p| self.multiplexers.routes.contains_key(&p)) { return None; }
        let grab = (3.0 * self.ui()).max(3.0);
        self.layout.splitters.iter().find(|s| s.rect.inset(-grab, -grab).contains(x, y))
    }

    pub(super) fn on_move(&mut self, x: f32, y: f32) {
        if self.primary_field_move(x) { self.mouse = (x, y); return; }
        let previous = self.mouse;
        let was_on_bar = self.chrome.tab_bar.contains(self.mouse.0, self.mouse.1);
        let was_on_sidebar = self.chrome.profile_sidebar.contains(self.mouse.0, self.mouse.1);
        self.mouse = (x, y);
        if !self.pending_closes.is_empty() && self.drag == Drag::None {
            let hit = self.undo_hit(x, y);
            self.dirty |= hit != self.undo_hit(previous.0, previous.1);
            if hit || self.undo_pressed {
                self.hover_link = None;
                self.set_cursor(if hit { CursorIcon::Hand } else { CursorIcon::Default });
                return;
            }
        }
        self.dirty |= self.task_rerun_at(previous.0, previous.1) != self.task_rerun_at(x, y);
        self.dirty |= self.search_fault_at(previous.0, previous.1) != self.search_fault_at(x, y);
        self.dirty |= self.overlay.is_some() && previous != self.mouse;
        if self.config_editor_mouse_move(x, y) { return; }
        if self.drag == Drag::None && (self.update_hovered(x, y) || self.config_notice_geometry().is_some_and(|geo| geo.frame.contains(x, y))) {
            self.hover = HitArea::Client;
            self.hover_link = None;
            self.set_cursor(CursorIcon::Default);
            self.dirty = true;
            return;
        }
        let hover = self.hit_test(x, y);
        if hover != self.hover {
            self.hover = hover;
            self.dirty = true;
        }
        if was_on_bar || was_on_sidebar || self.chrome.tab_bar.contains(x, y) {
            self.dirty = true;
        }
        match self.drag.clone() {
            Drag::Pointer(press, action) => return self.drag_binding(press, action, x, y),
            Drag::SnippetResize => {
                let w = crate::profile_sidebar::width((self.chrome.snippets.right() - x) / self.ui());
                if let Some(p) = self.snippet_panel.as_mut() { p.width = w; }
                self.set_cursor(CursorIcon::ResizeHorizontal);
                self.dirty = true;
                return;
            }
            Drag::SidebarResize { .. } => return self.resize_sidebar(x),
            Drag::Pane { pane, start, moved } => return self.drag_pane(pane, start, moved, x, y),
            Drag::SettingsScrollbar { page, grab } => return self.drag_settings_scrollbar(page, grab, y),
            Drag::TerminalScrollbar { pane, grab } => return self.drag_terminal_scrollbar(pane, grab, y),
            Drag::Select { pane, prompt_click, .. } => {
                if prompt_click.is_some_and(|(sx, sy)| (sx-x).abs().max((sy-y).abs()) >= 3.0*self.ui()) {
                    if let Drag::Select { prompt_click, .. } = &mut self.drag { *prompt_click = None; }
                }
                self.set_cursor(CursorIcon::Default);
                return self.move_selection(pane, x, y);
            }
            Drag::Report { pane, button } => {
                if let Some(rect) = self.layout.panes.iter().find(|(id, _)| *id == pane).map(|(_, r)| *r) {
                    self.report(pane, rect, MouseAction::Motion(Some(button)), x, y, Mods::NONE);
                }
                return;
            }
            Drag::Splitter { path, axis, span } => {
                let ratio = match axis {
                    Axis::Horizontal => (x - span.x) / span.w.max(1.0),
                    Axis::Vertical => (y - span.y) / span.h.max(1.0),
                };
                if let Some(tab) = self.tabs.get_mut(self.active) {
                    tab.root.set_ratio(&path, ratio);
                    self.resizing = true;
                }
                self.dirty = true;
                return;
            }
            Drag::Tab { index, start, grab, moved } => return self.drag_tab(index, start, grab, moved, x, y),
            _ => {}
        }
        if self.sidebar_move(x, y) {
            self.hover_link = None;
            return;
        }
        if self.tabs.is_empty() && self.overlay.is_none() && self.chrome.content.contains(x, y) {
            let hit = self.start_page().hit(x, y);
            self.set_cursor(if hit.is_some() { CursorIcon::Hand } else { CursorIcon::Default });
            self.dirty = true;
            return;
        }
        if self.settings.is_some() || self.files.is_some() {
            self.dirty |= self.chrome.content.contains(previous.0, previous.1);
            if self.chrome.content.contains(x, y) {
                self.dirty = true;
                self.hover_link = None;
                self.set_cursor(CursorIcon::Default);
                return;
            }
        }
        let modal = self.overlay.is_some() || self.paste_confirm.is_some() || self.close_confirm.is_some() || self.rename.is_some() || self.pane_rename.is_some() || self.sidebar_focused() || self.rearranging();
        if self.config.panes.focus_follows_mouse && !modal && self.drag == Drag::None {
            if let Some((pane, _)) = self.pane_at(x, y) {
                self.focus_pane(pane);
            }
        }
        if !modal && self.drag == Drag::None {
            if self.search_ruler_rect().is_some_and(|rect| rect.contains(x, y)) {
                self.hover_link = None;
                self.set_cursor(CursorIcon::Hand);
                self.dirty = true;
                return;
            }
            if let Some(cursor) = self.pane_at(x, y).and_then(|(pane, rect)| self.ssh_pointer_at(pane, rect, x, y)) {
                self.hover_link = None;
                self.set_cursor(cursor);
                self.dirty = true;
                return;
            }
            if self.pane_at(previous.0, previous.1).and_then(|(pane, rect)| self.ssh_pointer_at(pane, rect, previous.0, previous.1)).is_some() {
                self.dirty = true;
            }
            if self.terminal_scrollbar_at(x, y).is_some() {
                self.hover_link = None;
                self.set_cursor(CursorIcon::Hand);
                self.dirty = true;
                return;
            }
            self.dirty |= self.terminal_scrollbar_at(previous.0, previous.1).is_some();
        }
        self.update_hover_link(x, y);
        if self.mouse_mods.ctrl {
            self.dirty |= self.hovered_secret(previous, true) != self.hovered_secret(self.mouse, true);
        }
        let icon = if self.pane_header_at(x, y).is_some() {
            if self.pane_rename.is_some() { CursorIcon::Text } else { CursorIcon::Hand }
        } else if let Some(s) = self.splitter_at(x, y) {
            if s.axis == Axis::Horizontal {
                CursorIcon::ResizeHorizontal
            } else {
                CursorIcon::ResizeVertical
            }
        } else if self.hover_link.is_some() {
            CursorIcon::Hand
        } else {
            CursorIcon::Default
        };
        self.set_cursor(icon);
        if let Some((pane, rect)) = self.pane_at(x, y) {
            self.report(pane, rect, MouseAction::Motion(None), x, y, Mods::NONE);
        }
    }

    pub(super) fn update_hover_link(&mut self, x: f32, y: f32) -> bool {
        let link = if self.link_modifier_held(self.mouse_mods) { self.link_at(x, y) } else { None };
        if self.hover_link == link { return false; }
        self.hover_link = link;
        self.dirty = true;
        true
    }

    pub(crate) fn link_modifier_held(&self, held: Mods) -> bool {
        match self.config.terminal.link_modifier {
            LinkModifier::None => true,
            LinkModifier::Ctrl => held.ctrl,
            LinkModifier::Shift => held.shift,
        }
    }

    pub(crate) fn use_link(&mut self, link: HoverLink, copy: bool) {
        if copy {
            self.push(Effect::SetClipboard(self.redact_output(link.target)));
        } else if link.target.chars().any(char::is_control) {
            self.output_path_failed();
        } else if crate::quick_selection::is_url(&link.target) {
            self.push(Effect::Open(link.target));
        } else if !link.explicit || link.target.get(..7).is_some_and(|s| s.eq_ignore_ascii_case("file://")) {
            if let Some(effect) = self.open_output_path(link.pane, link.target.clone()) { self.push(effect); }
            else { self.path_is_elsewhere(); }
        } else { self.output_path_failed(); }
    }

    pub(crate) fn link_at(&mut self, x: f32, y: f32) -> Option<HoverLink> {
        if self.pointer_owner() != crate::pointer::Owner::Base || !matches!(self.drag, Drag::None) {
            return None;
        }
        let (pane, rect) = self.pane_at(x, y)?;
        if self.pane_header(pane, rect).contains(x, y) {
            return None;
        }
        let (line, col, _) = self.cell_at(pane, rect, x, y);
        let p = self.panes.get(&pane)?;
        self.link_cache.link(pane, &p.terminal, p.profile.is_local() && !p.profile.is_wsl(), line, col)
    }

    fn click_count(&mut self, x: f32, y: f32, clicks: u8, button: MouseButton) -> u8 {
        let now = Instant::now();
        let near = |px: f32, py: f32| (px - x).abs() < 4.0 * self.scale && (py - y).abs() < 4.0 * self.scale;
        let n = match self.last_click {
            Some((t, px, py, n, b)) if b == button && now.duration_since(t) < Duration::from_millis(500) && near(px, py) && clicks >= 2 => (n + 1).clamp(2, 3),
            Some((t, px, py, n, b)) if b == button && now.duration_since(t) < Duration::from_millis(500) && near(px, py) && n >= 2 => 3,
            _ => clicks.max(1),
        };
        self.last_click = Some((now, x, y, n, button));
        n
    }

    pub(super) fn on_down(&mut self, x: f32, y: f32, button: MouseButton, clicks: u8) {
        self.mouse = (x, y);
        if let Some((_, rects)) = self.crash_geometry().filter(|(r, _)| r.contains(x, y)) {
            if button == MouseButton::Left {
                if let Some(i) = rects.iter().position(|r| r.contains(x, y)) { self.choose_crash_action(crate::crash_notice::buttons()[i].1); }
            }
            return;
        }
        self.dirty = true;
        if let Some((_, undo)) = self.undo_toast_rect(self.clock()).filter(|(r, _)| r.contains(x, y)) {
            self.undo_pressed = button == MouseButton::Left && undo.contains(x, y);
            return;
        }
        if self.quick_selection.is_some() {
            self.cancel_quick_selection();
            return;
        }
        let chord = Chord { key: Key::Mouse(button), mods: self.mouse_mods };
        if self.capture_shortcut(chord) {
            return;
        }
        if self.primary_field_down(x, y, button, clicks) { return; }
        if button == MouseButton::Left {
            let target = self.layout.panes.iter().find(|(id, rect)| {
                self.panes.get(id).is_some_and(|p| !p.paste_progress.is_empty()) && crate::paste_editor::progress_rect(*rect, self.ui()).1.contains(x, y)
            }).map(|(id, _)| *id);
            if let Some(id) = target { self.panes.get_mut(&id).unwrap().paste_progress.pop_front(); return; }
        }
        if button == MouseButton::Left && self.accept_workspace_offer(x, y) { return; }
        if button == MouseButton::Left && self.layout.panes.iter().any(|(id, r)| self.layout.headers.contains(id) && r.contains(x, y)) {
            if let Some((id, _)) = self.layout.panes.iter().find(|(_, r)| r.contains(x, y)) { self.focus_pane(*id); }
            return;
        }
        if let Some(notice) = self.update_notice.as_mut() { notice.focus = None; }
        if self.config_notice_click(x, y) || self.update_click(x, y) {
            return;
        }
        if let Some(r) = self.rename.as_ref() {
            let inside = self.chrome.tabs.get(r.tab).is_some_and(|t| t.rect.contains(x, y));
            if !inside {
                self.commit_rename();
            } else if button == MouseButton::Left {
                return;
            }
        }
        if let Some(edit) = &self.pane_rename {
            if self.pane_header_at(x, y) == Some(edit.pane) && button == MouseButton::Left {
                return;
            }
            self.commit_pane_rename();
        }
        if self.sidebar_down(x, y, button, clicks) {
            return;
        }
        if self.files.is_some() && self.chrome.content.contains(x, y) {
            if button == MouseButton::Left {
                let n = self.click_count(x, y, clicks, button);
                self.files_click(x, y, n);
            } else if button == MouseButton::Right {
                self.files_context_menu(x, y);
            }
            return;
        }
        if self.settings.is_some() && self.chrome.content.contains(x, y) {
            if button == MouseButton::Right && self.open_profile_visibility_menu(x, y) { return; }
            if button == MouseButton::Middle && self.primary.enabled && self.config_editor_primary_click(x, y) { return; }
            if button == MouseButton::Left {
                self.settings_click(x, y);
            } else {
                self.non_keyboard_shortcut(chord);
            }
            return;
        }
        if self.tabs.is_empty() && self.chrome.content.contains(x, y) {
            if button == MouseButton::Left {
                let page = self.start_page();
                if let Some(i) = page.hit(x, y) {
                    self.start_selected = i;
                    self.launch_start_entry(page.entries[i]);
                }
            } else {
                self.non_keyboard_shortcut(chord);
            }
            return;
        }
        if button == MouseButton::Left && self.search_click(x, y) {
            return;
        }
        let hit = self.hit_test(x, y);
        if matches!(hit, HitArea::Minimize | HitArea::Maximize | HitArea::Close) {
            self.drag = Drag::Button(hit);
            return;
        }
        if !self.tab_bar_hidden() && self.chrome.tab_bar.contains(x, y) {
            if self.chrome.settings.contains(x, y) {
                if button == MouseButton::Left {
                    self.drag = Drag::SettingsButton;
                }
                return;
            }
            if self.chrome.tab_menu.contains(x, y) {
                if button == MouseButton::Left {
                    self.drag = Drag::TabProfiles;
                }
                return;
            }
            if self.chrome.more.contains(x, y) {
                if button == MouseButton::Left {
                    self.drag = Drag::MoreTabs;
                }
                return;
            }
            if self.chrome.plus.contains(x, y) {
                self.drag = Drag::Plus;
                return;
            }
            if let Some(i) = self.chrome.tabs.iter().position(|t| t.rect.contains(x, y)) {
                match button {
                    MouseButton::Middle => self.close_tab_asking(i),
                    MouseButton::Left if self.chrome.tabs[i].close.contains(x, y) => self.drag = Drag::TabClose(i),
                    MouseButton::Left if i == self.active && self.hidden_panes(i).is_some_and(|(_, r)| r.contains(x, y)) => self.run(Action::PaneMaximize),
                    MouseButton::Left if self.click_count(x, y, clicks, button) >= 2 => self.start_rename(i),
                    MouseButton::Left => {
                        let slot = &self.chrome.tabs[i];
                        let grab = (x - slot.rect.x, y - slot.rect.y);
                        self.drag = Drag::Tab { index: i, start: (x, y), grab, moved: false };
                    }
                    MouseButton::Right => self.open_tab_menu(i, x, y),
                    _ => { self.non_keyboard_shortcut(chord); }
                }
            }
            return;
        }
        if let Some(pane) = self.pane_header_at(x, y) {
            if button == MouseButton::Left && !self.rearranging() {
                if let Some(index) = self.pane_at(x, y).and_then(|(_, rect)| self.inspector_buttons(pane, rect)).and_then(|buttons| buttons.iter().position(|b| b.contains(x, y))) {
                    self.focus_pane(pane);
                    return self.inspector_action(pane, index == 1);
                }
            }
            if button == MouseButton::Left && self.pane_at(x, y).and_then(|(_, rect)| self.macro_chip(pane, rect)).is_some_and(|r| r.contains(x, y)) {
                return self.stop_macro(crate::i18n::t("Macro cancelled"));
            }
            if button == MouseButton::Left && !self.rearranging() && self.task_rerun_at(x, y) == Some(pane) {
                self.focus_pane(pane);
                return self.rerun_task();
            }
            if button == MouseButton::Left && !self.rearranging() && self.pane_at(x, y).and_then(|(_, rect)| self.task_shell_button(pane, rect)).is_some_and(|r| r.contains(x, y)) {
                self.focus_pane(pane);
                return self.open_task_shell(pane);
            }
            if !self.rearranging() && self.pane_at(x, y).is_some_and(|(_, rect)| self.ssh_toolbar_click(pane, rect, x, y, button)) {
                return;
            }
            match button {
                MouseButton::Left => {
                    self.focus_pane(pane);
                    if self.click_count(x, y, clicks, button) >= 2 {
                        self.start_pane_rename(pane);
                    } else {
                        self.start_pane_drag(pane, x, y);
                    }
                }
                MouseButton::Right => {
                    self.focus_pane(pane);
                    self.open_terminal_menu(x, y);
                }
                _ => {}
            }
            return;
        }
        if button == MouseButton::Left && self.mouse_mods.alt && self.rearranging() {
            if let Some((pane, _)) = self.pane_at(x, y) {
                self.focus_pane(pane);
                self.start_pane_drag(pane, x, y);
                return;
            }
        }
        if let Some(s) = self.splitter_at(x, y) {
            self.drag = Drag::Splitter { path: s.path.clone(), axis: s.axis, span: s.span };
            return;
        }
        let Some((pane, rect)) = self.pane_at(x, y) else {
            self.non_keyboard_shortcut(chord);
            return;
        };
        if button == MouseButton::Left && self.git_view_pointer(pane, x, y, None) { return; }
        if self.file_viewers.contains_key(&pane) && button == MouseButton::Left { return self.viewer_click(pane, x, y); }
        if self.ssh_auth_click(pane, self.pane_terminal_rect(pane, rect), x, y, button) {
            if button == MouseButton::Left { self.focus_pane(pane); }
            return;
        }
        if self.broadcast.is_some() && y >= rect.bottom() - view::hint_height(self.ui())
            && self.broadcast_live(pane) && self.tabs.get(self.active).is_some_and(|tab| tab.root.contains(pane)) {
            self.broadcast = None;
            self.dirty = true;
            return;
        }
        self.focus_pane(pane);
        if button == MouseButton::Left && self.command_block_click(pane, rect, x, y) { return; }
        if button == MouseButton::Left && self.start_terminal_scrollbar_drag(x, y) { return; }
        let count = self.click_count(x, y, clicks, button);
        let press = crate::mouse_bindings::Press { pane, start: (x, y), button, clicks: count, mods: self.mouse_mods };
        if let Some(action) = self.bound_drag(&press) {
            self.drag = Drag::Pointer(press, action);
        } else {
            self.terminal_click(press, rect);
        }
    }

    fn terminal_click(&mut self, press: crate::mouse_bindings::Press, rect: Rect) {
        use crate::mouse_bindings::Gesture;
        let crate::mouse_bindings::Press { pane, start: (x, y), button, clicks, mods: held } = press;
        let chord = Chord { key: Key::Mouse(button), mods: held };
        let gesture = match clicks { 2 => Some(Gesture::DoubleClick), 3 => Some(Gesture::TripleClick), _ => None };
        let counted = gesture.map(|g| Chord { key: Key::Gesture(g, button), mods: held });
        let reporting = self.panes.get(&pane).is_some_and(|p| p.terminal.lock().mode().intersects(TermMode::MOUSE_MODE));
        for candidate in counted.into_iter().chain([chord]) {
            if self.pointer_binding_allowed(candidate, reporting) && self.non_keyboard_shortcut(candidate) { return; }
        }
        if !held.shift && self.report(pane, rect, MouseAction::Press(button), x, y, held) {
            self.drag = Drag::Report { pane, button };
            return;
        }
        match button {
            MouseButton::Left => {
                let n = clicks;
                let (line, col, side) = self.cell_at(pane, rect, x, y);
                let ty = match n {
                    1 if held.alt => SelectionType::Block,
                    1 => SelectionType::Simple,
                    2 => SelectionType::Semantic,
                    _ => SelectionType::Lines,
                };
                let mut had_selection = false;
                if let Some(p) = self.panes.get(&pane) {
                    let mut t = p.terminal.lock();
                    let point = t.viewport_point(line, col);
                    had_selection = t.has_selection();
                    if n == 1 && held.shift && had_selection {
                        t.update_selection(point, side);
                    } else {
                        t.start_selection(ty, point, side);
                        if n > 1 {
                            t.update_selection(point, side);
                        }
                    }
                }
                let open_link = self.link_modifier_held(held);
                if open_link {
                    self.hover_link = self.link_at(x, y);
                }
                let prompt_click = (!had_selection && n == 1 && held == Mods::NONE && self.config.terminal.click_moves_cursor).then_some((x, y));
                self.drag = Drag::Select { pane, button, open_link, prompt_click, scroll: None };
            }
            MouseButton::Right => match self.config.terminal.right_click {
                RightClick::Menu => self.open_terminal_menu(x, y),
                RightClick::Clipboard => {
                    if self.copy() {
                        self.clear_selection(pane);
                    } else {
                        self.request_paste();
                    }
                }
                RightClick::Paste => self.request_paste(),
                RightClick::Off => {}
            },
            MouseButton::Middle if self.config.terminal.paste_on_middle_click => self.middle_paste(pane),
            _ => {}
        }
    }

    pub(super) fn on_up(&mut self, x: f32, y: f32, button: MouseButton) {
        if button == MouseButton::Left && std::mem::take(&mut self.undo_pressed) {
            if self.undo_hit(x, y) { self.undo_close(); }
            self.dirty = true;
            return;
        }
        if button == MouseButton::Left && self.primary_field_up() { return; }
        if button == MouseButton::Left && self.config_editor_mouse_up() {
            self.dirty = true;
            return;
        }
        if let Drag::Pointer(press, _) = self.drag {
            if press.button != button { return; }
            self.drag = Drag::None;
            if let Some(rect) = self.layout.panes.iter().find(|(id, _)| *id == press.pane).map(|(_, r)| *r) {
                self.terminal_click(press, rect);
            }
        }
        if matches!(self.drag, Drag::Select { button: owner, .. } | Drag::Report { button: owner, .. } if owner != button) { return; }
        if matches!(self.drag, Drag::SettingsScrollbar { .. } | Drag::TerminalScrollbar { .. }) && button != MouseButton::Left { return; }
        let drag = std::mem::replace(&mut self.drag, Drag::None);
        self.dirty = true;
        match drag {
            Drag::SidebarResize { width } if button == MouseButton::Left => self.save_sidebar_width(width),
            Drag::Pane { pane, moved: true, .. } if button == MouseButton::Left => self.finish_pane_drag(pane, x, y),
            Drag::Tab { index, moved, .. } if button == MouseButton::Left => self.finish_tab_drag(index, moved, x, y),
            Drag::SettingsScrollbar { page, grab } => self.drag_settings_scrollbar(page, grab, y),
            Drag::TerminalScrollbar { pane, grab } => self.drag_terminal_scrollbar(pane, grab, y),
            Drag::Select { pane, open_link, prompt_click, .. } => {
                let has = self.panes.get(&pane).is_some_and(|p| p.terminal.lock().has_selection());
                if !has {
                    self.clear_selection(pane);
                    if open_link && button == MouseButton::Left {
                        if let Some(link) = self.link_at(x, y).filter(|l| self.hover_link.as_ref() == Some(l)) {
                            return self.use_link(link, false);
                        }
                    }
                    if prompt_click.is_some_and(|(sx, sy)| (sx-x).abs().max((sy-y).abs()) < 3.0*self.ui()) {
                        self.click_input_cursor(pane, x, y);
                    }
                } else {
                    self.copy_from(pane, true);
                }
            }
            Drag::Report { pane, .. } => {
                if let Some(rect) = self.layout.panes.iter().find(|(id, _)| *id == pane).map(|(_, r)| *r) {
                    self.report(pane, rect, MouseAction::Release(button), x, y, Mods::NONE);
                }
            }
            Drag::Button(area) if self.hit_test(x, y) == area => self.run(match area {
                HitArea::Minimize => Action::MinimizeWindow,
                HitArea::Maximize => Action::ToggleMaximize,
                _ => Action::CloseWindow,
            }),
            Drag::TabClose(i) if self.chrome.tabs.get(i).is_some_and(|t| t.close.contains(x, y)) => self.close_tab_asking(i),
            Drag::TabProfiles if button == MouseButton::Left && self.chrome.tab_menu.contains(x, y) => {
                self.open_overlay(OverlayKind::TabProfiles);
            }
            Drag::MoreTabs if button == MouseButton::Left && self.chrome.more.contains(x, y) => self.run(Action::TabSwitcher),
            Drag::SettingsButton if button == MouseButton::Left && !self.tab_bar_hidden() && self.chrome.settings.contains(x, y) => {
                self.run(Action::Settings);
            }
            Drag::Plus if self.chrome.plus.contains(x, y) => self.open_default_tab(),
            Drag::SettingsCard(_) => self.dirty = true,
            _ => {}
        }
    }

    pub(super) fn on_wheel(&mut self, dx: f32, dy: f32, pixels: Option<f32>) {
        if self.quick_selection.is_some() {
            return;
        }
        use crate::input::WheelDirection;
        if !dx.is_finite() || !dy.is_finite() { return; }
        let Some(direction) = WheelDirection::from_delta(dx, dy) else { return };
        let chord = Chord { key: Key::Wheel(direction), mods: self.mouse_mods };
        if self.capture_shortcut(chord) {
            return;
        }
        let vertical = matches!(direction, WheelDirection::Up | WheelDirection::Down);
        if vertical && self.update_wheel(dy) {
            return;
        }
        let (x, y) = self.mouse;
        if vertical && self.sidebar_wheel(x, y, dy, pixels) {
            return;
        }
        if self.files.is_some() {
            if vertical { self.files_wheel(dy, pixels); }
            return;
        }
        if self.settings.is_some() {
            if !self.non_keyboard_shortcut(chord) && vertical {
                self.settings_wheel(dy, pixels);
            }
            return;
        }
        let Some((pane, rect)) = self.pane_at(x, y) else {
            self.non_keyboard_shortcut(chord);
            return;
        };
        let lines = dy * if pixels.is_some() { 3.0 } else { self.config.mouse.wheel_lines() as f32 };
        if self.git_view_pointer(pane, x, y, Some(-lines.round() as isize)) { return; }
        if let Some(view) = self.file_viewers.get_mut(&pane) {
            if self.mouse_mods.ctrl && matches!(&*view.document, crate::file_viewer::Document::Image(_)) {
                view.zoom = (view.zoom * 1.2f32.powf(dy.clamp(-8.0, 8.0))).clamp(0.1, 16.0);
            } else if self.mouse_mods.shift || !vertical {
                view.left = view.left.saturating_add_signed((-(if vertical { dy } else { dx }) * 4.0).round() as isize);
            } else { view.scroll(-lines.round() as isize); }
            self.dirty = true;
            return;
        }
        if self.pane_header(pane, rect).contains(x, y) {
            self.non_keyboard_shortcut(chord);
            return;
        }
        if self.ssh_auth.contains_key(&pane) || self.ssh_host_keys.contains_key(&pane) {
            if vertical { self.ssh_auth_wheel(pane, self.pane_terminal_rect(pane, rect), dy); }
            return;
        }
        let action = match direction {
            WheelDirection::Up => MouseAction::WheelUp,
            WheelDirection::Down => MouseAction::WheelDown,
            WheelDirection::Left => MouseAction::WheelLeft,
            WheelDirection::Right => MouseAction::WheelRight,
        };
        let local_scroll = vertical && chord.mods.shift;
        let reporting = self.panes.get(&pane).is_some_and(|p| p.terminal.lock().mode().intersects(TermMode::MOUSE_MODE));
        if self.pointer_binding_allowed(chord, reporting) && self.non_keyboard_shortcut(chord)
            || !local_scroll && self.report(pane, rect, action, x, y, chord.mods)
            || !vertical
        {
            return;
        }
        let Some(p) = self.panes.get_mut(&pane) else { return };
        p.scroll_acc += lines;
        let lines = p.scroll_acc.trunc() as i32;
        if lines == 0 {
            return;
        }
        p.scroll_acc -= lines as f32;
        let mode = p.terminal.lock().mode();
        if !local_scroll && mode.contains(TermMode::ALT_SCREEN) && mode.contains(TermMode::ALTERNATE_SCROLL) {
            let seq: &[u8] = if lines > 0 { if mode.contains(TermMode::APP_CURSOR) { b"\x1bOA" } else { b"\x1b[A" } } else if mode.contains(TermMode::APP_CURSOR) { b"\x1bOB" } else { b"\x1b[B" };
            let bytes = seq.repeat(lines.unsigned_abs() as usize);
            self.effects.push(Effect::Write { pane, origin: None, bytes });
        } else {
            p.terminal.lock().scroll(Scroll::Delta(lines));
            self.dirty = true;
        }
    }

    pub fn hit_test(&self, x: f32, y: f32) -> HitArea {
        if self.pointer_owner() != crate::pointer::Owner::Base || self.tab_bar_hidden() {
            return HitArea::Client;
        }
        let c = &self.chrome;
        if c.min.contains(x, y) {
            HitArea::Minimize
        } else if c.max.contains(x, y) {
            HitArea::Maximize
        } else if c.close.contains(x, y) {
            HitArea::Close
        } else if c.caption.contains(x, y) && !c.plus.contains(x, y) && !c.more.contains(x, y) && !c.tab_menu.contains(x, y)
            && !c.settings.contains(x, y) && !c.tabs.iter().any(|t| t.rect.contains(x, y))
        {
            HitArea::Caption
        } else {
            HitArea::Client
        }
    }
}
