use crate::app::App;
use crate::input::{CursorIcon, Key, Mods};
use crate::keymap::Action;
use crate::motion::{eased, UNFOLD_ITEM, UNFOLD_STEP, UNFOLD_STEP_MAX};
use aster_gfx::render::Rect;
use std::borrow::Cow;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq)]
pub enum Entry {
    Item { label: Cow<'static, str>, action: Action, enabled: bool },
    Separator,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Menu {
    pub entries: Vec<Entry>,
    pub at: (f32, f32),
    pub selected: Option<usize>,
    pub(crate) width: f32,
    pub(crate) scroll: f32,
    pub(crate) profile: Option<String>,
    pub(crate) workspace: Option<crate::workspace_panel::Id>,
    pub(crate) snippet: Option<String>,
    pub(crate) opened_at: Instant,
    pub(crate) process_request: Option<(u64, u32)>,
    pub(crate) link: Option<crate::app::HoverLink>,
    pub(crate) secret: Option<crate::secret_mask::Secret>,
    pub(crate) command: Option<crate::command_output::CommandTarget>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MenuGeometry {
    pub frame: Rect,
    pub rows: Vec<(usize, Rect)>,
    pub separators: Vec<Rect>,
    pub(crate) opens_up: bool,
    pub(crate) more: Option<[Rect; 2]>,
    pub(crate) first: usize,
    pub(crate) last_first: usize,
}

impl MenuGeometry {
    pub(crate) fn unfolded(&self, t: f32) -> Rect {
        let h = self.frame.h * t;
        let y = if self.opens_up { self.frame.bottom() - h } else { self.frame.y };
        Rect::new(self.frame.x, y, self.frame.w, h)
    }
}

fn item_delay(item: usize) -> Duration {
    UNFOLD_STEP.saturating_mul(u32::try_from(item).unwrap_or(u32::MAX)).min(UNFOLD_STEP_MAX)
}

pub(crate) fn item_progress(opened: Instant, now: Instant, item: usize) -> f32 {
    eased(opened + item_delay(item), now, UNFOLD_ITEM)
}

const WIDTH: f32 = 260.0;
pub(crate) const MAX_WIDTH: f32 = 440.0;
const ITEM_H: f32 = 30.0;
const ITEM_MIN: f32 = 20.0;
const MORE_H: f32 = 14.0;
const SEPARATOR_H: f32 = 9.0;
const WHEEL_ROWS: f32 = 3.0;
pub(crate) const PAD: f32 = 5.0;

impl Entry {
    pub(crate) fn shown_label(&self) -> &str {
        match self {
            Self::Item { label: Cow::Borrowed(label), .. } => crate::i18n::t(label),
            Self::Item { label: Cow::Owned(label), .. } => label,
            Self::Separator => "",
        }
    }
}

fn item(label: &'static str, action: Action, enabled: bool) -> Entry {
    Entry::Item { label: Cow::Borrowed(label), action, enabled }
}

impl Menu {
    pub(crate) fn shortcut_action(&self, i: usize) -> Option<&Action> {
        if self.profile.is_some() || self.snippet.is_some() || self.workspace.is_some() { return None; }
        match self.entries.get(i)? {
            Entry::Item { action, label, enabled } if *enabled || matches!(label, Cow::Borrowed(_)) => Some(action),
            _ => None,
        }
    }

    pub(crate) fn lists_pages(&self) -> bool {
        matches!(self.entries.first(), Some(Entry::Item { action: Action::SettingsTab(_), .. }))
    }

    pub(crate) fn enabled(&self, i: usize) -> bool {
        matches!(self.entries.get(i), Some(Entry::Item { enabled: true, .. }))
    }

    fn step(&mut self, delta: isize) {
        let n = self.entries.len() as isize;
        if n == 0 || !(0..n as usize).any(|i| self.enabled(i)) {
            return;
        }
        let mut i = match self.selected {
            Some(s) => s as isize,
            None if delta > 0 => -1,
            None => n,
        };
        loop {
            i = (i + delta).rem_euclid(n);
            if self.enabled(i as usize) {
                self.selected = Some(i as usize);
                return;
            }
        }
    }

    pub fn action(&self, i: usize) -> Option<Action> {
        match self.entries.get(i) {
            Some(Entry::Item { action, enabled: true, .. }) => Some(action.clone()),
            _ => None,
        }
    }
}

pub fn geometry(menu: &Menu, s: f32, bounds: (f32, f32)) -> MenuGeometry {
    let w = menu.width.max(WIDTH * s).min(MAX_WIDTH * s).round().min(bounds.0);
    let items = menu.entries.iter().filter(|e| matches!(e, Entry::Item { .. })).count();
    let separators = menu.entries.len() - items;
    let natural_height = 2.0 * PAD + items as f32 * ITEM_H + separators as f32 * SEPARATOR_H;
    let row_scale = s.min(bounds.1 / natural_height).max(s * ITEM_MIN / ITEM_H);
    let pad = (PAD * row_scale).floor();
    let item_h = (ITEM_H * row_scale).floor();
    let sep_h = (SEPARATOR_H * row_scale).floor();
    let height = |e: &Entry| if matches!(e, Entry::Separator) { sep_h } else { item_h };
    let full = 2.0 * pad + menu.entries.iter().map(height).sum::<f32>();
    let scrolls = full > bounds.1 && menu.entries.len() > 1;
    let h = if scrolls { bounds.1.floor() } else { full };
    let strip = if scrolls { (MORE_H * s).floor() } else { 0.0 };
    let room = h - 2.0 * (pad + strip);
    let mut last_first = 0;
    if scrolls {
        let mut used = 0.0;
        last_first = menu.entries.iter().rposition(|e| { used += height(e); used > room }).map_or(0, |i| (i + 1).min(menu.entries.len() - 1));
    }
    let first = (menu.scroll.max(0.0).round() as usize).min(last_first);
    let x = menu.at.0.min(bounds.0 - w - 4.0 * s).max(0.0).round();
    let opens_up = menu.at.1 + h > bounds.1;
    let y = if opens_up { (menu.at.1 - h).max(0.0) } else { menu.at.1 }.round();
    let frame = Rect::new(x, y, w, h);
    let mut rows = Vec::new();
    let mut separators = Vec::new();
    let mut top = y + pad + strip;
    let limit = if scrolls { top + room } else { f32::INFINITY };
    for (i, e) in menu.entries.iter().enumerate().skip(first) {
        if i > first && top + height(e) > limit { break; }
        match e {
            Entry::Separator => {
                separators.push(Rect::new(x + pad, top + (sep_h / 2.0).floor(), w - 2.0 * pad, (1.0 * s).round().max(1.0)));
                top += sep_h;
            }
            Entry::Item { .. } => {
                rows.push((i, Rect::new(x + pad, top, w - 2.0 * pad, item_h)));
                top += item_h;
            }
        }
    }
    let more = scrolls.then(|| [y + pad, y + h - pad - strip].map(|top| Rect::new(x + pad, top, w - 2.0 * pad, strip)));
    MenuGeometry { frame, rows, separators, opens_up, more, first, last_first }
}

pub(crate) fn is_menu_key(key: Key, mods: Mods) -> bool {
    (key == Key::Apps && mods == Mods::NONE) || (key == Key::F(10) && mods == Mods { shift: true, ..Mods::NONE })
}

impl App {
    #[cfg(test)]
    pub(crate) fn menu_open(&self) -> bool {
        self.menu.is_some()
    }

    pub fn menu_geometry(&self) -> Option<MenuGeometry> {
        self.menu.as_ref().map(|m| geometry(m, self.ui(), self.size))
    }

    fn open_menu(&mut self, entries: Vec<Entry>, x: f32, y: f32) {
        self.overlay = None;
        self.commit_rename();
        self.menu = Some(Menu { entries, at: (x, y), selected: None, width: 0.0, scroll: 0.0, profile: None, snippet: None, workspace: None, process_request: None, link: None, secret: None, command: None, opened_at: self.clock() });
        self.set_cursor(CursorIcon::Default);
        self.hover_state.menu = Default::default();
        self.dirty = true;
    }

    pub(crate) fn open_tab_menu(&mut self, index: usize, x: f32, y: f32) {
        if index >= self.tabs.len() {
            return;
        }
        self.activate(index);
        self.open_menu(self.tab_menu_entries(index), x, y);
        if let Some(pid) = self.panes.get(&self.tabs[index].focus)
            .filter(|p| p.profile.is_local() && !p.profile.viewer && p.exited.is_none()).and_then(|p| p.pid).filter(|pid| *pid != 0) {
            let request = crate::close::command_probe_id();
            self.menu.as_mut().unwrap().process_request = Some((request, pid));
            self.push(crate::app::Effect::ForegroundChild { request, pid });
        }
    }

    pub(crate) fn menu_probe_ready(&mut self, request: u64, pid: u32, child: Option<(u32, String)>) {
        let live = self.focused_pane().and_then(|pane| self.panes.get(&pane)).is_some_and(|p| p.pid == Some(pid) && p.exited.is_none());
        let Some(menu) = self.menu.as_mut().filter(|m| m.process_request == Some((request, pid))) else { return };
        menu.process_request = None;
        if let Some((child, name)) = child.filter(|_| live) {
            let label = crate::i18n::tf("Running: {name} ({pid})", &[("name", &name), ("pid", &child.to_string())]);
            menu.entries.push(Entry::Item { label: Cow::Owned(label), action: Action::ChangePaneProfile, enabled: false });
            self.dirty = true;
        }
    }

    pub(crate) fn tab_menu_entries(&self, index: usize) -> Vec<Entry> {
        let tab = self.tabs.get(index);
        let live = |label, action| { let enabled = self.applicable(&action); item(label, action, enabled) };
        let mut entries = vec![
            item("New tab", Action::NewTab, true),
            live("Duplicate", Action::DuplicateTab),
            live("Duplicate as administrator", Action::DuplicateAsAdmin),
            item("Rename", Action::RenameTab, true),
            item("Change profile…", Action::ChangePaneProfile, tab.is_some_and(|t| self.panes.get(&t.focus).is_some_and(|p| !p.profile.viewer))),
            item(if tab.is_some_and(|t| t.pinned) { "Unpin tab" } else { "Pin tab" }, Action::PinTab, true),
            item("Color", Action::SetTabColor, true),
            item(if tab.is_some_and(|t| t.command_watch.armed()) { "Cancel command notification" } else { "Notify when the command finishes" }, Action::NotifyCommand, tab.is_some() && self.can_watch_command(index)),
            live(if tab.is_some_and(|t| t.output_watch.is_some()) { "Cancel output notification" } else { "Notify on next output" }, Action::NotifyOutput),
        ];
        if self.focused_pane().is_some_and(|id| self.panes.contains_key(&id)) {
            entries.push(item("Save as a profile", Action::SaveAsProfile, true));
            if self.can_save_layout() {
                entries.push(item("Save the layout as a profile", Action::SaveLayout, true));
            }
        }
        entries.extend([
            Entry::Separator,
            item("Move left", Action::MoveTabLeft, index > 0 && self.can_move_tab(index, index - 1)),
            item("Move right", Action::MoveTabRight, self.can_move_tab(index, index + 1)),
            live("Panes to separate tabs", Action::ExplodeTab),
            live("Combine all tabs", Action::CombineTabs),
            Entry::Separator,
            item("Close", Action::CloseTab, true),
            live("Close other tabs", Action::CloseOtherTabs),
            live("Close tabs to the right", Action::CloseTabsToRight),
            live("Close tabs to the left", Action::CloseTabsToLeft),
            live("Reopen closed tab", Action::ReopenTab),
        ]);
        self.append_extension_menu(&mut entries, aster_ext::Menu::Tab);
        entries
    }

    pub(crate) fn open_file_path_menu(&mut self, x: f32, y: f32) {
        let view = self.files.as_ref().and_then(|p| p.entry(p.selected)).is_some_and(|e| !e.dir);
        self.open_menu(vec![item("Copy path", Action::CopyRemotePath, true), item("Open in viewer", Action::ViewRemoteFile, view), item("Open in split", Action::OpenOutputInSplit, view)], x, y);
    }

    pub(crate) fn open_menu_for_focus(&mut self) -> bool {
        if let Some(page) = &self.files {
            let row = page.selected;
            let Some((_, r)) = self.files_geometry().and_then(|geo| geo.rows.into_iter().find(|(i, _)| *i == row)) else { return false };
            self.files_context_menu(r.x + r.h, r.y + r.h * 0.5);
        } else if self.settings.is_some() || !self.sidebar_focused() || !self.open_sidebar_menu() {
            return false;
        }
        if let Some(menu) = self.menu.as_mut() { menu.step(1); }
        self.menu.is_some()
    }

    pub(crate) fn open_cursor_menu(&mut self) {
        let caret = self.ime_area;
        self.open_terminal_menu(caret.x, caret.y + caret.h * 0.5);
        if let Some(menu) = self.menu.as_mut() {
            menu.at.1 = caret.bottom();
            menu.step(1);
        }
    }

    pub(crate) fn open_terminal_menu(&mut self, x: f32, y: f32) {
        let link = self.link_at(x, y);
        let secret = self.secret_at(x, y);
        let mut entries = self.terminal_menu_entries();
        let command = self.command_target_at(x, y);
        if command.is_some() {
            entries.splice(0..0, [
                item("Copy command output", Action::CopyCommandOutput, true),
                item("Copy command", Action::CopyCommandText, true),
                item("Copy command and output", Action::CopyCommandAndOutput, true),
                item("Select output", Action::SelectOutput, true),
                item("Save output to file…", Action::SaveCommandOutput, true),
                item("Run command again", Action::RunCommandAgain, true),
                Entry::Separator,
            ]);
        }
        if link.is_some() {
            entries.splice(0..0, [item("Open link", Action::OpenLink, true), item("Copy link", Action::CopyLink, true), Entry::Separator]);
        }
        if secret.is_some() { entries.insert(0, item("Copy secret", Action::CopySecret, true)); }
        self.open_menu(entries, x, y);
        let menu = self.menu.as_mut().unwrap();
        menu.link = link;
        menu.secret = secret;
        menu.command = command;
    }

    pub(crate) fn terminal_menu_entries(&self) -> Vec<Entry> {
        let selection = self.focused_terminal().is_some_and(|t| t.lock().has_selection());
        let live = |label, action| { let enabled = self.applicable(&action); item(label, action, enabled) };
        let mut entries = vec![
            live("Copy", Action::Copy),
            item("Paste", Action::Paste, true),
            live("Select all", Action::SelectAll),
            live("Clear", Action::Clear),
            Entry::Separator,
            live("Open in split", Action::OpenOutputInSplit),
            item("Split to the right", Action::SplitRight, true),
            item("Split to the bottom", Action::SplitBottom, true),
            live("Rename pane", Action::RenamePane),
            live("Change pane profile", Action::ChangePaneProfile),
            live("Rearrange panes", Action::RearrangePanes),
            live("Move pane to a new tab", Action::PaneToTab),
            item("Close pane", Action::ClosePane, true),
            Entry::Separator,
            item("Search", Action::Search, true),
            live("Remote files", Action::OpenFiles),
            item("SFTP transfers", Action::SftpTransfers, true),
            item("Settings", Action::Settings, true),
        ];
        if selection {
            entries.insert(1, item("Save selection as snippet", Action::SaveSelectionAsSnippet, true));
        }
        if self.focused_pane().is_some_and(|pane| self.can_rerun_task(pane)) {
            entries.insert(0, item("Rerun task", Action::RerunTask, true));
        }
        if self.serial_pane().is_some() {
            entries.extend([
                Entry::Separator,
                item("Change the serial port speed", Action::SerialSpeed, true),
            ]);
        }
        if self.live_serial_pane().is_some() {
            entries.push(item("Send a break on the serial line", Action::SerialBreak, true));
        }
        self.append_extension_menu(&mut entries, aster_ext::Menu::Terminal);
        entries
    }

    pub(crate) fn open_workspace_menu(&mut self, workspace: crate::workspace_panel::Id, pinned: bool, x: f32, y: f32) {
        self.open_menu(vec![item("Rename", Action::RenameWorkspace, true), item("Color", Action::WorkspaceColor, true),
            item(if pinned { "Unpin workspace" } else { "Pin workspace" }, Action::PinWorkspace, true),
            item("Edit workspace note", Action::EditWorkspaceNote, true), item("Set workspace default profile", Action::WorkspaceProfile, true),
            Entry::Separator, item("Delete", Action::DeleteWorkspace, true)], x, y);
        self.menu.as_mut().unwrap().workspace = Some(workspace);
    }

    pub(crate) fn open_page_menu(&mut self, current: usize, x: f32, y: f32) {
        self.open_menu(crate::settings::PAGES.iter().enumerate().map(|(k, name)| item(name, Action::SettingsTab(k), true)).collect(), x, y);
        if let Some(menu) = self.menu.as_mut() { menu.selected = Some(current); }
        self.reveal_menu_row();
    }

    pub(crate) fn open_snippet_menu(&mut self, snippet: String, x: f32, y: f32) {
        let writable = !self.config.read_only();
        self.open_menu(vec![item("Rename", Action::RenameTab, writable), item("Edit", Action::Settings, writable), item("Delete", Action::CloseTab, writable)], x, y);
        if let Some(menu) = self.menu.as_mut() { menu.snippet = Some(snippet); }
    }

    pub(crate) fn open_sidebar_group_menu(&mut self, key: String, x: f32, y: f32) {
        self.open_menu(vec![item("Open all", Action::OpenProfileGroup(key), true)], x, y);
    }

    pub(crate) fn open_profile_visibility_menu(&mut self, x: f32, y: f32) -> bool {
        let Some(geo) = self.presented_settings().filter(|geo| geo.list.contains(x, y)) else { return false };
        let Some(page) = &self.settings else { return false };
        let Some(profile) = geo.rows.iter().rev().find_map(|r| match r.kind {
            crate::settings::RowKind::Item(i) if r.rect.contains(x, y) => page.profile_at(page.shown[i]),
            _ => None,
        }) else { return false };
        let id = profile.id.clone();
        let label = if profile.hidden { "Show" } else { "Hide" };
        self.open_menu(vec![item(label, Action::ManageProfiles, !self.config.read_only())], x, y);
        if let Some(menu) = &mut self.menu { menu.profile = Some(id); }
        true
    }

    pub(crate) fn open_sidebar_profile_menu(&mut self, profile: String, x: f32, y: f32) {
        self.open_menu(vec![
            item("Open", Action::NewTab, true),
            item("Open in split", Action::SplitRight, true),
            item("Edit", Action::Settings, true),
        ], x, y);
        if let Some(menu) = self.menu.as_mut() {
            menu.profile = Some(profile);
        }
    }

    pub(crate) fn close_menu(&mut self) {
        if self.menu.take().is_some() {
            self.dirty = true;
        }
    }

    fn run_menu(&mut self, i: usize) {
        let Some(action) = self.menu.as_ref().and_then(|m| m.action(i)) else { return };
        let workspace = self.menu.as_mut().and_then(|m| m.workspace.take());
        let snippet = self.menu.as_mut().and_then(|m| m.snippet.take());
        let profile = self.menu.as_mut().and_then(|m| m.profile.take());
        let link = self.menu.as_mut().and_then(|m| m.link.take());
        let secret = self.menu.as_mut().and_then(|m| m.secret.take());
        let command = self.menu.as_mut().and_then(|m| m.command.take());
        self.close_menu();
        if let Some(target) = command.filter(|_| matches!(action, Action::CopyCommandOutput | Action::CopyCommandText | Action::CopyCommandAndOutput | Action::SelectOutput | Action::SaveCommandOutput | Action::RunCommandAgain)) {
            return self.command_target_action(target, action);
        }
        if action == Action::CopySecret {
            if let Some(value) = secret { self.push(crate::app::Effect::SetClipboard(value.to_string())); }
            return;
        }
        if matches!(action, Action::OpenLink | Action::CopyLink) {
            if let Some(link) = link { self.use_link(link, action == Action::CopyLink); }
            return;
        }
        if let Some(workspace) = workspace { self.workspace_action(workspace, action); }
        else if let Some(snippet) = snippet { self.snippet_menu_action(snippet, action); }
        else if let Some(profile) = profile {
            if action == Action::ManageProfiles { self.toggle_profile_hidden(&profile); }
            else { self.run_sidebar_profile(&profile, action); }
        } else { self.run(action); }
    }

    fn reveal_menu_row(&mut self) {
        let Some(geo) = self.menu_geometry() else { return };
        let (s, size) = (self.ui(), self.size);
        let Some(menu) = self.menu.as_mut() else { return };
        let Some(selected) = menu.selected else { return };
        for first in geo.first.min(selected)..=selected {
            menu.scroll = first as f32;
            if geometry(menu, s, size).rows.iter().any(|(i, _)| *i == selected) { return; }
        }
    }

    fn scroll_menu(&mut self, entries: f32) -> bool {
        let Some(geo) = self.menu_geometry().filter(|geo| geo.more.is_some()) else { return false };
        let Some(menu) = self.menu.as_mut() else { return false };
        menu.scroll = (menu.scroll + entries).clamp(0.0, geo.last_first as f32);
        self.dirty = true;
        true
    }

    pub(crate) fn menu_wheel(&mut self, dy: f32) {
        let (x, y) = self.mouse;
        if !self.menu_geometry().is_some_and(|geo| geo.frame.contains(x, y)) || !self.scroll_menu(-dy * WHEEL_ROWS) { return self.close_menu(); }
        self.menu_hover(x, y);
    }

    pub(crate) fn menu_key(&mut self, key: Key) {
        let Some(menu) = self.menu.as_mut() else { return };
        self.dirty = true;
        match key {
            Key::Escape => self.close_menu(),
            Key::Up => menu.step(-1),
            Key::Down | Key::Tab => menu.step(1),
            Key::Home => {
                menu.selected = None;
                menu.step(1);
            }
            Key::End => {
                menu.selected = None;
                menu.step(-1);
            }
            Key::Enter | Key::Space => {
                if let Some(i) = menu.selected {
                    self.run_menu(i);
                }
            }
            _ => {}
        }
        self.reveal_menu_row();
    }

    pub(crate) fn menu_hover(&mut self, x: f32, y: f32) {
        let Some(geo) = self.menu_geometry() else { return };
        let Some(menu) = self.menu.as_mut() else { return };
        let hovered = geo.rows.iter().find(|(i, r)| r.contains(x, y) && menu.enabled(*i)).map(|(i, _)| *i);
        if (hovered.is_some() || !geo.frame.contains(x, y)) && menu.selected != hovered {
            menu.selected = hovered;
            self.dirty = true;
        }
    }

    pub(crate) fn menu_click(&mut self, x: f32, y: f32) {
        let Some(geo) = self.menu_geometry() else { return };
        if !geo.frame.contains(x, y) {
            return self.close_menu();
        }
        if let Some(at) = geo.more.and_then(|more| more.iter().position(|r| r.contains(x, y))) {
            self.scroll_menu(if at == 0 { -WHEEL_ROWS } else { WHEEL_ROWS });
        } else if let Some((i, _)) = geo.rows.iter().find(|(_, r)| r.contains(x, y)) {
            self.run_menu(*i);
        }
    }
}

#[cfg(test)]
#[path = "../test/menu.rs"]
mod tests;
