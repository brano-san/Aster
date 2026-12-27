use crate::app::{App, Drag, Tab, SETTINGS_PANE};
use crate::config::{Appearance, TabBarPosition, TabWidth};
use crate::input::{Key, Mods};
use crate::panes::{Node, PaneId, Side};
use crate::rearrange::DropZone;
use aster_gfx::render::Rect;

pub const TAB_H: f32 = 36.0;
pub(crate) type SwitcherRow = (usize, Rect, bool);

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TabSlot {
    pub rect: Rect,
    pub close: Rect,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Chrome {
    pub tab_bar: Rect,
    pub caption: Rect,
    pub key_chip: Rect,
    pub tabs: Vec<TabSlot>,
    pub more: Rect,
    pub hidden: usize,
    pub plus: Rect,
    pub tab_menu: Rect,
    pub settings: Rect,
    pub min: Rect,
    pub max: Rect,
    pub close: Rect,
    pub content: Rect,
    pub profile_sidebar: Rect,
    pub snippets: Rect,
    pub workspaces: Rect,
    pub vertical: bool,
}

pub fn chrome(w: f32, h: f32, s: f32, tabs: usize, pinned: usize, active: usize, appearance: &Appearance) -> Chrome {
    let mut layout = chrome_frame(w, h, s, appearance);
    layout.place_tabs(s, tabs, pinned, active, appearance, None);
    layout
}

fn chrome_frame(w: f32, h: f32, s: f32, appearance: &Appearance) -> Chrome {
    use TabBarPosition::*;
    let position = appearance.tab_bar_position;
    let vertical = matches!(position, Left | Right);
    let row = (TAB_H * s).round();
    let system = appearance.window_frame == crate::config::WindowFrame::System;
    let caption_h = (if system { 0.0 } else if position == Top { row } else { (32.0 * s).round() }).min(h);
    let caption = Rect::new(0.0, 0.0, w, caption_h);
    let button_w = (46.0 * s).round().min((w / 3.0).floor());
    let caption_button = |n| Rect::new(w - n * button_w, 0.0, button_w, caption_h);
    let (min, max, close) = if system { Default::default() } else { (caption_button(3.0), caption_button(2.0), caption_button(1.0)) };
    let below = Rect::new(0.0, caption_h, w, h - caption_h);
    let side = (220.0 * s).round().min((w / 2.0).floor());
    let bottom = row.min(below.h);
    let (tab_bar, content) = match position {
        Top if system => (Rect::new(0.0, 0.0, w, bottom), Rect::new(0.0, bottom, w, h - bottom)),
        Top => (caption, below),
        Bottom => (Rect::new(0.0, h - bottom, w, bottom), Rect::new(0.0, below.y, w, below.h - bottom)),
        Left => (Rect::new(0.0, below.y, side, below.h), Rect::new(side, below.y, w - side, below.h)),
        Right => (Rect::new(w - side, below.y, side, below.h), Rect::new(0.0, below.y, w - side, below.h)),
    };
    Chrome { tab_bar, caption, min, max, close, content, vertical, ..Chrome::default() }
}

impl Chrome {
    fn place_tabs(&mut self, s: f32, tabs: usize, pinned: usize, active: usize, appearance: &Appearance, table: Option<&str>) {
        self.tab_menu = Rect::default();
        self.more = Rect::default();
        let tab_bar = self.tab_bar;
        let row = (TAB_H * s).round();
        let top = appearance.tab_bar_position == TabBarPosition::Top;
        let span = if self.vertical { tab_bar.h } else if top && self.min.w > 0.0 { self.min.x } else { tab_bar.w };
        let margin = (8.0 * s).round().min(span);
        let plus_span = row.min(span - margin);
        let settings_span = if span - margin - plus_span >= row { row } else { 0.0 };
        let available = span - margin - plus_span - settings_span;
        let chip_span = table.map_or(0.0, |name| if self.vertical { row } else { (24.0 + 8.0 * name.chars().take(24).count() as f32) * s }).min(available * 0.4);
        let remaining = available - chip_span;
        if chip_span > 0.0 {
            let start = span - margin - settings_span - chip_span;
            self.key_chip = if self.vertical { Rect::new(tab_bar.x + margin, tab_bar.y + start, (tab_bar.w - 2.0 * margin).max(0.0), chip_span) }
                else { Rect::new(tab_bar.x + start, tab_bar.y, chip_span, tab_bar.h) };
        }
        let menu_width = (24.0 * s).round();
        let menu_span = if appearance.tab_menu_button && remaining >= menu_width { menu_width } else { 0.0 };
        let gap = (4.0 * s).round().min(remaining - menu_span);
        let available = (remaining - menu_span - gap - (12.0 * s).round()).max(0.0);
        let pin_width = (48.0 * s).round();
        let preferred = (if appearance.tab_width == TabWidth::Fixed { 200.0 } else { 220.0 } * s).round();
        let regular_width = ((available - pinned as f32 * pin_width) / tabs.saturating_sub(pinned).max(1) as f32)
            .clamp((84.0 * s).round(), preferred).floor();
        let tab_span = |i| if self.vertical { row } else if i < pinned { pin_width } else { regular_width };
        let wanted = (24.0 * s).round() + if self.vertical { 0.0 } else { (10.0 * s).round() };
        let more_span = if (0..tabs).map(tab_span).sum::<f32>() > available && available >= wanted + (48.0 * s).round() { wanted } else { 0.0 };
        let available = available - more_span;
        let active = active.min(tabs.saturating_sub(1));
        let mut first = active;
        let mut occupied = tab_span(active);
        let mut visible_pins = 0;
        while visible_pins < pinned.min(active) && occupied + tab_span(visible_pins) <= available {
            occupied += tab_span(visible_pins);
            visible_pins += 1;
        }
        while first > visible_pins && occupied + tab_span(first - 1) <= available {
            first -= 1;
            occupied += tab_span(first);
        }
        let inset = (6.0 * s).round();
        let mut cursor = margin;
        let slots = &mut self.tabs;
        slots.clear();
        slots.reserve(tabs);
        for i in 0..tabs {
            let length = tab_span(i).min(available);
            if (visible_pins..first).contains(&i) || cursor + length > margin + available {
                slots.push(TabSlot { rect: Rect::new(tab_bar.x, tab_bar.y, 0.0, 0.0), close: Rect::default() });
                continue;
            }
            let rect = if self.vertical {
                let width = if i < pinned { pin_width } else { preferred };
                Rect::new(tab_bar.x + inset.min(tab_bar.w), tab_bar.y + cursor, width.min((tab_bar.w - 2.0 * inset).max(0.0)), length)
            } else {
                let pad = inset.min(tab_bar.h);
                Rect::new(cursor, tab_bar.y + if top { pad } else { 0.0 }, length, tab_bar.h - pad)
            };
            let close_size = (24.0 * s).round().min(rect.h);
            let close = if appearance.tab_close_buttons && i >= pinned && rect.w >= close_size + 2.0 * inset {
                Rect::new(rect.right() - close_size - inset, rect.y + ((rect.h - close_size) / 2.0).round(), close_size, close_size)
            } else {
                Rect::default()
            };
            slots.push(TabSlot { rect, close });
            cursor += length;
        }
        self.hidden = slots.iter().filter(|slot| slot.rect.w <= 0.0 || slot.rect.h <= 0.0).count();
        let more_at = cursor + gap;
        cursor += more_span;
        self.plus = if self.vertical {
            Rect::new(tab_bar.x + inset.min(tab_bar.w), tab_bar.y + cursor + gap, row.min((tab_bar.w - inset).max(0.0)), plus_span)
        } else {
            let height = (row * 0.8).round().min(tab_bar.h);
            let pad = if top { inset.min(tab_bar.h - height) } else { 0.0 };
            Rect::new(cursor + gap, tab_bar.y + ((tab_bar.h + pad - height) / 2.0).round(), plus_span, height)
        };
        if more_span > 0.0 {
            let plus = self.plus;
            self.more = if self.vertical { Rect::new(plus.x, tab_bar.y + more_at, plus.w, more_span) } else { Rect::new(more_at, plus.y, more_span, plus.h) };
        }
        if menu_span > 0.0 {
            let plus = self.plus;
            self.tab_menu = if self.vertical {
                Rect::new(plus.x, plus.bottom(), plus.w, menu_span)
            } else {
                Rect::new(plus.right(), plus.y, menu_span, plus.h)
            };
        }
        if settings_span > 0.0 {
            let start = span - margin - settings_span;
            self.settings = if self.vertical {
                Rect::new(self.plus.x, tab_bar.y + start, self.plus.w, settings_span)
            } else if top {
                Rect::new(tab_bar.x + start, tab_bar.y + (tab_bar.h - self.plus.h) / 2.0, settings_span, self.plus.h)
            } else {
                Rect::new(tab_bar.x + start, self.plus.y, settings_span, self.plus.h)
            };
        }
    }
}

pub fn bare_chrome(w: f32, h: f32) -> Chrome {
    Chrome { content: Rect::new(0.0, 0.0, w, h), ..Chrome::default() }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rename {
    pub tab: usize,
    pub text: String,
}

#[derive(Default)]
pub(crate) struct MruTabs {
    order: Vec<u64>,
    selected: Option<usize>,
}

impl MruTabs {
    pub(crate) fn ranks(&self) -> impl Fn(u64) -> usize + '_ {
        let index = (self.order.len() > 32).then(|| self.order.iter().enumerate()
            .map(|(i, &key)| (key, i)).collect::<std::collections::HashMap<_, _>>());
        move |key| match &index {
            Some(index) => index.get(&key).copied(),
            None => self.order.iter().position(|&entry| entry == key),
        }.unwrap_or(usize::MAX)
    }

    pub(crate) fn visit(&mut self, key: u64) {
        if self.order.first() != Some(&key) {
            self.cancel();
            self.order.retain(|&old| old != key);
            self.order.insert(0, key);
        }
    }

    pub(crate) fn remove(&mut self, key: u64) {
        if let Some(index) = self.order.iter().position(|&old| old == key) {
            self.order.remove(index);
            self.selected = self.selected.filter(|&i| i != index && self.order.len() > 1).map(|i| if i > index { i - 1 } else { i });
        }
    }

    fn step(&mut self, live: &[u64], reverse: bool) {
        if self.selected.is_none() {
            if live.len() <= 32 {
                self.order.retain(|key| live.contains(key));
                for key in live {
                    if !self.order.contains(key) { self.order.push(*key); }
                }
            } else {
                let mut missing: std::collections::HashSet<_> = live.iter().copied().collect();
                self.order.retain(|key| missing.remove(key));
                self.order.extend(live.iter().filter(|key| missing.remove(*key)));
            }
        }
        let count = self.order.len();
        if count > 1 {
            let current = self.selected.unwrap_or(0);
            self.selected = Some((current + if reverse { count - 1 } else { 1 }) % count);
        }
    }

    pub(crate) fn selection(&self) -> Option<(&[u64], usize)> {
        self.selected.map(|index| (self.order.as_slice(), index))
    }

    fn finish(&mut self) -> Option<u64> {
        self.selected.take().map(|index| self.order[index])
    }

    pub(crate) fn cancel(&mut self) {
        self.selected = None;
    }
}

impl App {
    pub(crate) fn tab_chrome(&self) -> Chrome {
        self.tab_chrome_with(Vec::new())
    }

    pub(crate) fn refresh_chrome(&mut self) {
        let slots = std::mem::take(&mut self.chrome.tabs);
        self.chrome = self.tab_chrome_with(slots);
    }

    fn tab_chrome_with(&self, slots: Vec<TabSlot>) -> Chrome {
        let (w, h) = self.size;
        let mut chrome = if self.tab_bar_hidden() {
            bare_chrome(w, h)
        } else {
            let mut frame = chrome_frame(w, h, self.ui(), &self.config.appearance);
            frame.tabs = slots;
            let table = self.key_table.as_ref().filter(|_| frame.tab_bar.h > 0.0).map(|table| table.name.as_str());
            frame.place_tabs(self.ui(), self.tabs.len(), self.tabs.partition_point(|tab| tab.pinned), self.active, &self.config.appearance, table);
            frame
        };
        self.place_workspace_panel(&mut chrome);
        self.place_profile_sidebar(&mut chrome);
        self.place_snippets(&mut chrome);
        chrome
    }

    pub(crate) fn tab_label(&self, index: usize) -> String {
        let mut label = String::new();
        self.write_tab_label(index, &mut label);
        label
    }

    pub(crate) fn write_tab_label(&self, index: usize, out: &mut String) {
        use std::fmt::Write;
        let tab = &self.tabs[index];
        if tab.pinned && self.config.appearance.tab_index {
            let _ = write!(out, "{}", index + 1);
        } else if tab.pinned && self.config.appearance.tab_icon {
        } else if self.config.appearance.tab_index {
            let _ = write!(out, "{}  ", index + 1);
            self.write_tab_title(tab, out);
        } else {
            self.write_tab_title(tab, out);
        }
    }

    pub(crate) fn drag_tab(&mut self, mut index: usize, start: (f32, f32), grab: (f32, f32), moved: bool, x: f32, y: f32) {
        if !moved && (x - start.0).abs().max((y - start.1).abs()) <= 6.0 * self.ui() {
            return;
        }
        if self.chrome.tab_bar.contains(x, y) {
            let target = self.chrome.tabs.iter().position(|slot| {
                if self.chrome.vertical { slot.rect.contains(slot.rect.x, y) } else { slot.rect.contains(x, slot.rect.y) }
            });
            if let Some(target) = target.filter(|&target| index != target && self.can_move_tab(index, target)) {
                let active = self.tabs[self.active].key;
                let source = self.tabs.remove(index);
                self.tabs.insert(target, source);
                self.active = self.tabs.iter().position(|tab| tab.key == active).unwrap_or(target);
                index = target;
                self.chrome = self.tab_chrome();
            }
        }
        self.drag = Drag::Tab { index, start, grab, moved: true };
        self.dirty = true;
    }

    fn can_drop_tab(&self, index: usize) -> bool {
        index != self.active && self.files.is_none()
            && [index, self.active].into_iter().all(|i| self.tabs.get(i).is_some_and(|tab| self.panes.contains_key(&tab.focus) && !self.multiplexers.routes.contains_key(&tab.focus)))
    }

    pub(crate) fn tab_drag_hover(&self) -> Option<(Rect, DropZone)> {
        let Drag::Tab { index, moved: true, .. } = self.drag else { return None };
        if !self.can_drop_tab(index) { return None; }
        self.pane_drop_at(None, self.mouse.0, self.mouse.1).map(|(_, rect, zone)| (rect, zone))
    }

    pub(crate) fn finish_tab_drag(&mut self, index: usize, moved: bool, x: f32, y: f32) {
        if moved && self.can_drop_tab(index) {
            if let Some((pane, _, zone)) = self.pane_drop_at(None, x, y) {
                if self.tabs[self.active].root.contains(pane) {
                    let side = match zone { DropZone::Side(side) => side, DropZone::Center => Side::Right };
                    let source = self.tabs.remove(index);
                    self.mru.remove(source.key);
                    self.active -= usize::from(index < self.active);
                    let destination = &mut self.tabs[self.active];
                    destination.include_output_tree(&self.panes, &source.root);
                    destination.root.split_tree(pane, side, source.root);
                    destination.zoomed = None;
                    destination.focus = source.focus;
                    self.stop_rearranging();
                    self.prompt_pending_serial();
                    self.dirty = true;
                    return;
                }
            }
        }
        let clicked = self.chrome.tabs.get(index).is_some_and(|slot| slot.rect.contains(x, y));
        if clicked || (moved && self.chrome.tab_bar.contains(x, y)) {
            self.activate(index);
        }
    }

    pub(crate) fn move_pane_to_tab(&mut self) {
        let Some(tab) = self.tabs.get_mut(self.active) else { return };
        let pane = tab.focus;
        if self.multiplexers.routes.contains_key(&pane) { return; }
        let order = tab.root.panes();
        let Some(index) = order.iter().position(|&id| id == pane) else { return };
        if !tab.root.remove(pane) {
            return;
        }
        tab.exclude_output_panes(&self.panes, [pane]);
        let remaining = order.into_iter().filter(|&id| id != pane).collect::<Vec<_>>();
        let origin = remaining[index.saturating_sub(1)];
        tab.focus = origin;
        tab.zoomed = None;
        self.remember_tab_origin(origin);
        let at = self.tab_insert_index(false);
        self.tabs.insert(at, Tab::new(Node::Leaf(pane), pane));
        self.active = at;
        self.stop_rearranging();
        self.prompt_pending_serial();
        self.update_announcer(self.clock());
        self.dirty = true;
    }

    pub(crate) fn switch_mru(&mut self, action: crate::keymap::Action, held: bool) {
        let Some(tab) = self.tabs.get(self.active) else { return };
        self.mru.visit(tab.key);
        let live: Vec<_> = self.tabs.iter().map(|tab| tab.key).collect();
        self.mru.step(&live, action == crate::keymap::Action::PreviousMruTab);
        if !held {
            self.finish_mru();
        }
        self.dirty = true;
    }

    pub(crate) fn mru_layout(&self) -> Option<(Rect, Vec<SwitcherRow>)> {
        let (order, selected) = self.mru.selection()?;
        let s = self.ui();
        let (w, h) = self.size;
        let row_h = (30.0 * s).round().max(1.0);
        let pad = (6.0 * s).round();
        let count = order.len().min(8).min(((h - 4.0 * pad) / row_h) as usize);
        if count == 0 || w < 6.0 * pad { return None; }
        let first = selected.saturating_sub(count / 2).min(order.len() - count);
        let width = (320.0 * s).round().min(w - 2.0 * pad);
        let height = count as f32 * row_h + 2.0 * pad;
        let frame = Rect::new(((w - width) / 2.0).round(), ((h - height) / 2.0).round(), width, height);
        let rows = order[first..first + count].iter().enumerate().filter_map(|(i, key)| {
            let tab = self.tabs.iter().position(|tab| tab.key == *key)?;
            Some((tab, Rect::new(frame.x + pad, frame.y + pad + row_h * i as f32, width - 2.0 * pad, row_h), first + i == selected))
        }).collect();
        Some((frame, rows))
    }

    pub(crate) fn finish_mru(&mut self) {
        if let Some(key) = self.mru.finish() {
            if let Some(index) = self.tabs.iter().position(|tab| tab.key == key) {
                self.activate(index);
            }
            self.dirty = true;
        }
    }

    pub(crate) fn hidden_panes(&self, index: usize) -> Option<(usize, Rect)> {
        let (tab, slot, s) = (self.tabs.get(index)?, self.chrome.tabs.get(index)?, self.ui());
        let hidden = tab.zoomed.map(|_| tab.root.panes().len().saturating_sub(1)).filter(|count| *count > 0)?;
        if tab.pinned || slot.rect.w < 90.0 * s || self.rename.as_ref().is_some_and(|edit| edit.tab == index) { return None; }
        let right = if slot.close.w > 0.0 { slot.close.x - 4.0 * s } else { slot.rect.right() - 10.0 * s };
        let (w, h) = ((28.0 * s).round(), (18.0 * s).round());
        Some((hidden, Rect::new((right - w).round(), slot.rect.y + ((slot.rect.h - h) / 2.0).round(), w, h)))
    }

    pub(crate) fn tab_insert_index(&self, pinned: bool) -> usize {
        let boundary = self.tabs.partition_point(|tab| tab.pinned);
        if pinned { boundary } else { (self.active + 1).min(self.tabs.len()).max(boundary) }
    }

    pub(crate) fn can_move_tab(&self, from: usize, to: usize) -> bool {
        self.tabs.get(from).zip(self.tabs.get(to)).is_some_and(|(a, b)| a.pinned == b.pinned)
    }

    pub(crate) fn toggle_pin(&mut self) {
        if self.active >= self.tabs.len() {
            return;
        }
        self.commit_rename();
        let mut tab = self.tabs.remove(self.active);
        tab.pinned = !tab.pinned;
        self.active = self.tabs.partition_point(|t| t.pinned);
        self.tabs.insert(self.active, tab);
        self.dirty = true;
    }

    pub fn open_tab_at(&mut self, profile: crate::profile::Profile, cwd: Option<String>) {
        let cwd = cwd.filter(|_| profile.ssh.is_none() || self.config.ssh.client != crate::config::SshClient::Native);
        self.insert_profile_tab(profile, cwd);
    }

    pub(crate) fn insert_profile_tab(&mut self, profile: crate::profile::Profile, cwd: Option<String>) {
        self.insert_tab_in_folder(profile, cwd, None);
    }

    pub(crate) fn insert_tab_in_folder(&mut self, profile: crate::profile::Profile, cwd: Option<String>, lookup: Option<crate::folders::Lookup>) -> Option<&mut crate::app::Tab> {
        let title = profile.layout.as_ref().map(|_| profile.name.clone());
        let (root, focus) = self.profile_tree(profile, cwd, None)?;
        if let Some(p) = self.panes.get_mut(&focus) { p.folder.inherited = lookup; }
        self.cancel_tab_interactions();
        self.hide_floating();
        self.set_first_workspace_folder(focus);
        self.background_launches.extend(root.panes());
        let mut tab = crate::app::Tab::new(root, focus);
        tab.title = title;
        let at = self.tab_insert_index(false);
        self.tabs.insert(at, tab);
        self.active = at;
        self.mru.visit(self.tabs[at].key);
        self.overlay = None;
        self.cancel_scheme_preview();
        self.prompt_pending_serial();
        self.update_announcer(self.clock());
        self.dirty = true;
        self.tabs.get_mut(at)
    }

    pub fn open_named_profile(&mut self, name: &str) -> bool {
        let Some(profile) = self.find_profile(name) else {
            self.toast(crate::i18n::tf("No profile named {name}", &[("name", name)]), crate::app::TOAST);
            return false;
        };
        self.note_recent(&profile.id);
        self.open_tab(profile);
        true
    }

    pub fn find_profile(&self, name: &str) -> Option<crate::profile::Profile> {
        self.profile_named(name).cloned()
    }

    pub(crate) fn profile_named(&self, name: &str) -> Option<&crate::profile::Profile> {
        let name = name.trim();
        self.profiles.iter().find(|p| p.id == name).or_else(|| self.profiles.iter().find(|p| p.name.eq_ignore_ascii_case(name)))
    }

    #[cfg(test)]
    pub(crate) fn run_command(&mut self, command: &[String], cwd: Option<String>) {
        self.run_task(command, cwd, false);
    }

    pub fn run_task(&mut self, command: &[String], cwd: Option<String>, pause: bool) {
        let Some((program, args)) = command.split_first() else { return };
        let mut profile = crate::profile::Profile::new("run", &command.join(" "), program, &[]);
        profile.args = args.to_vec();
        profile.cwd.clone_from(&cwd);
        profile.hold = true;
        self.open_tab_at(profile, cwd.clone());
        let Some(pane) = self.tabs.get(self.active).and_then(|tab| self.panes.get_mut(&tab.focus)) else { return };
        let Some(launch) = pane.pending.as_mut() else { return };
        launch.args.clone_from(&pane.source_profile.args);
        if cwd.is_some() {
            launch.cwd = cwd;
        }
        pane.task_launch = Some(Box::new(launch.clone()));
        if pause {
            pane.pending = None;
            pane.task_paused = true;
            let command: String = crate::settings::join_args(command).chars().filter(|c| !c.is_control()).collect();
            let prompt = crate::i18n::tf("Press Enter to run: {command}", &[("command", &command)]);
            pane.terminal.lock().feed(format!("{prompt}\r\n").as_bytes());
        }
    }

    pub(crate) fn task_key(&mut self, key: crate::input::Key) -> bool {
        use crate::input::Key;
        let Some(pane) = self.focused_pane() else { return false };
        let Some(state) = self.panes.get_mut(&pane) else { return false };
        if state.disconnected {
            if key != Key::Enter { return false; }
            self.restart_session(pane);
        } else if state.task_paused {
            match key {
                Key::Escape => self.close_pane(pane),
                Key::Enter => {
                    state.task_paused = false;
                    state.pending = state.task_launch.as_deref().cloned();
                    if !self.background_launches.contains(&pane) { self.background_launches.push(pane); }
                    self.dirty = true;
                }
                _ => return false,
            }
        } else if self.can_rerun_task(pane) {
            match key {
                Key::Enter => self.rerun_task(),
                Key::Char('S') => self.open_task_shell(pane),
                _ => return false,
            }
        } else { return false; }
        true
    }

    pub(crate) fn open_task_shell(&mut self, pane: crate::panes::PaneId) {
        if !self.can_rerun_task(pane) { return; }
        let Some(mut shell) = self.default_profile().filter(|p| p.is_local())
            .or_else(|| self.profiles.iter().find(|p| p.is_local()).cloned()) else { return };
        if let Some(cwd) = self.panes[&pane].task_launch.as_ref().and_then(|launch| launch.cwd.clone()) {
            shell.cwd = Some(cwd);
        }
        self.replace_pane_with(pane, shell);
    }

    pub fn start_delegated_window(&mut self, token: String) {
        self.open_delegated_console(token);
        self.delegated_window = self.panes.values().any(|p| p.delegated);
    }

    pub fn open_delegated_console(&mut self, token: String) {
        if !crate::default_terminal::valid_token(&token) {
            return;
        }
        let mut profile = crate::profile::Profile::new("run", crate::i18n::t("Console application"), "cmd.exe", &[]);
        // Never restore this one-shot launch. Keep attachment errors visible.
        profile.hold = true;
        profile.on_exit = crate::profile::OnExit::Auto;
        let Some(focus) = self.insert_tab_in_folder(profile, None, None).map(|tab| tab.focus) else { return };
        let Some(pane) = self.panes.get_mut(&focus) else { return };
        if let Some(launch) = pane.pending.as_mut() {
            pane.delegated = true;
            launch.delegation = Some(token);
        }
    }

    pub(crate) fn close_delegated_console(&mut self, pane: PaneId) {
        // Return to the previous tab only if the console still has focus.
        if self.tabs.get(self.active).is_some_and(|tab| tab.root == Node::Leaf(pane)) {
            if let Some(index) = self.mru.order.get(1).and_then(|key| self.tabs.iter().position(|tab| tab.key == *key)) {
                self.activate(index);
            }
        }
        self.close_pane(pane);
    }

    pub(crate) fn cancel_tab_interactions(&mut self) {
        if matches!(self.drag, Drag::Tab { .. } | Drag::TabClose(_) | Drag::Splitter { .. }) { self.drag = Drag::None; }
        self.rename = None;
        self.menu = None;
        self.hover_link = None;
    }

    #[cfg(test)]
    pub(crate) fn renaming(&self) -> Option<&Rename> {
        self.rename.as_ref()
    }

    pub(crate) fn start_rename(&mut self, tab: usize) {
        if tab < self.tabs.len() {
            self.activate(tab);
            self.rename = Some(Rename { tab, text: self.tab_title(tab) });
            self.dirty = true;
        }
    }

    pub(crate) fn commit_rename(&mut self) {
        let Some(r) = self.rename.take() else { return };
        if let Some(tab) = self.tabs.get_mut(r.tab) {
            let text = r.text.trim();
            tab.title = (!text.is_empty()).then(|| text.to_owned());
        }
        self.dirty = true;
    }

    pub(crate) fn rename_key(&mut self, key: Key, mods: Mods) {
        let Some(r) = self.rename.as_mut() else { return };
        self.dirty = true;
        match key {
            Key::Enter | Key::Tab => self.commit_rename(),
            Key::Escape => self.rename = None,
            Key::Backspace if mods.ctrl => r.text.clear(),
            Key::Backspace => {
                r.text.pop();
            }
            Key::Char('V') if mods.ctrl => self.request_paste(),
            _ => {}
        }
    }

    pub(crate) fn rename_text(&mut self, text: &str) {
        let Some(r) = self.rename.as_mut() else { return };
        r.text.extend(text.chars().filter(|c| !c.is_control()));
        self.dirty = true;
    }

    pub(crate) fn close_tabs_except(&mut self, keep: impl Fn(usize, usize) -> bool) {
        let active = self.active;
        let reps: Vec<_> = self.tabs.iter().enumerate().filter(|(i, tab)| !tab.pinned && !keep(*i, active)).map(|(_, t)| t.focus).collect();
        if !reps.is_empty() {
            self.request_close(crate::close::CloseTarget::Tabs(reps));
        }
    }

    pub fn tab_title(&self, index: usize) -> String {
        let Some(tab) = self.tabs.get(index) else { return String::new() };
        self.title_for_tab(tab)
    }

    pub(crate) fn title_for_tab(&self, tab: &Tab) -> String {
        let mut title = String::new();
        self.write_tab_title(tab, &mut title);
        title
    }

    pub(crate) fn public_tab_title(&self, tab: &Tab) -> String {
        if self.panes.get(&tab.focus).is_none_or(|p| !p.profile.private) {
            return self.title_for_tab(tab);
        }
        let Some(pane) = tab.root.panes().into_iter().filter_map(|id| self.panes.get(&id)).find(|p| !p.profile.private) else { return String::new() };
        pane.title.clone().unwrap_or_else(|| pane.profile.name.clone())
    }

    pub(crate) fn write_tab_title(&self, tab: &Tab, out: &mut String) {
        if tab.focus == SETTINGS_PANE {
            out.push_str(crate::i18n::t("Settings"));
            return;
        }
        if let Some(t) = &tab.title {
            out.push_str(t);
            return;
        }
        let Some(pane) = self.panes.get(&tab.focus) else { return };
        let base = pane.title.as_deref().unwrap_or(&pane.profile.name);
        if pane.profile.private && !pane.profile.viewer {
            crate::i18n::append(out, crate::i18n::t("Private: {title}"), &[("title", base)]);
        } else if pane.profile.elevated {
            crate::i18n::append(out, crate::i18n::t("Administrator: {title}"), &[("title", base)]);
        } else {
            out.push_str(base);
        }
    }
}

#[cfg(test)]
#[path = "../test/tabs.rs"]
mod tests;
