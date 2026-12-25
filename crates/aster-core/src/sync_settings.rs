use crate::app::{App, Effect};
use crate::i18n::{t, tf};
use crate::input::{Key, Mods};
use crate::settings::{InlineEdit, Row as SettingRow, SettingsPage, PAGES, SYNC};
use crate::sync::{self, Backend, Entry, Operation, Part, Status};
use aster_gfx::render::Rect;

pub(crate) const BACKENDS: &[(&str, &str)] = &[("off", "Off"), ("folder", "Folder"), ("git", "Git"), ("https", "HTTPS")];

pub(crate) fn part(key: &str) -> Option<Part> {
    Some(match key.strip_prefix("sync.parts.")? {
        "shortcuts" => Part::Shortcuts,
        "appearance" => Part::Appearance,
        "profiles" => Part::Profiles,
        "terminal" => Part::Terminal,
        "vault" => Part::Vault,
        _ => return None,
    })
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Page {
    pub backend: Backend,
    pub ready: bool,
    pub entries: Vec<Entry>,
    pub delete: Option<String>,
    pub action: usize,
}

impl Page {
    pub fn setting_visible(&self, key: &str) -> bool {
        match key {
            "sync.backend" | "info.sync-status" => true,
            "sync.url" => self.backend == Backend::Https,
            "sync.folder" => self.backend == Backend::Folder,
            "sync.repository" => self.backend == Backend::Git,
            _ => self.backend != Backend::Off,
        }
    }

    pub fn row(&self, index: usize) -> Option<Row> {
        if !self.ready { return None; }
        if self.backend == Backend::Https { return (index == 0).then_some(Row::Https); }
        match index {
            0 => Some(Row::Store),
            1 => Some(Row::New),
            index => self.entries.get(index - 2).map(|_| Row::Entry(index - 2)),
        }
    }

    pub fn confirming(&self, row: Row) -> bool {
        if let Row::Entry(index) = row {
            return self.entries.get(index).is_some_and(|entry| self.delete.as_ref() == Some(&entry.name));
        }
        false
    }

    pub fn labels(&self, row: Row) -> (String, String) {
        match row {
            Row::Https => (t("HTTPS configuration").into(), t("Credentials are stored by the operating system").into()),
            Row::Store => (t("Stored configurations").into(), if self.entries.is_empty() { t("No snapshots to display").into() } else { String::new() }),
            Row::New => (t("New configuration snapshot").into(), t("Save the selected parts under a new name").into()),
            Row::Entry(index) => {
                let entry = &self.entries[index];
                let machine = if entry.machine.is_empty() { t("Unknown machine") } else { &entry.machine };
                let detail = if self.confirming(row) { t("Delete this snapshot from the store?").into() }
                    else { format!("{} · {machine}", sync::date(entry.modified)) };
                (entry.name.clone(), detail)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Row { Store, Https, New, Entry(usize) }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Button { Token, Refresh, New, Download, Upload, AskDelete, Delete, Cancel }

impl Button {
    pub fn label(self) -> &'static str {
        match self {
            Self::Token => t("Set token"),
            Self::Refresh => t("Refresh"),
            Self::New => t("Upload as new"),
            Self::Download => t("Download"),
            Self::Upload => t("Upload"),
            Self::AskDelete => t("Delete config"),
            Self::Delete => t("Confirm delete"),
            Self::Cancel => t("Cancel"),
        }
    }
}

impl Row {
    pub fn buttons(self, confirming: bool, editing: bool) -> &'static [Button] {
        match self {
            Self::Https => &[Button::Download, Button::Upload, Button::Token],
            Self::Store => &[Button::Refresh],
            Self::New if editing => &[Button::Upload],
            Self::New => &[Button::New],
            Self::Entry(_) if confirming => &[Button::Delete, Button::Cancel],
            Self::Entry(_) => &[Button::Download, Button::Upload, Button::AskDelete],
        }
    }

    pub fn stacked(self, width: f32, scale: f32) -> bool {
        match self {
            Self::Store => width < 330.0 * scale,
            Self::Https | Self::New | Self::Entry(_) => width < 560.0 * scale,
        }
    }

    pub fn control(self, row: Rect, scale: f32) -> Rect {
        let pad = (14.0 * scale).round();
        let h = (30.0 * scale).round();
        if self.stacked(row.w, scale) {
            return Rect::new(row.x + pad, row.bottom() - h - 8.0 * scale, (row.w - 2.0 * pad).max(1.0), h);
        }
        let limit = match self {
            Self::Store => 140.0,
            Self::New => 335.0,
            Self::Https | Self::Entry(_) => 318.0,
        };
        let w = (limit * scale).min(row.w * 0.56).round();
        Rect::new(row.right() - pad - w, row.y + ((row.h - h) / 2.0).round(), w, h)
    }
}

pub(crate) fn button_rects(control: Rect, scale: f32, count: usize, editing: bool) -> Vec<Rect> {
    let gap = (5.0 * scale).round();
    let width = match (count, editing) {
        (1, true) => (96.0 * scale).min(control.w * 0.4).round(),
        (1, false) => (172.0 * scale).min(control.w).round(),
        _ => ((control.w - gap * (count - 1) as f32) / count as f32).floor(),
    };
    let start = control.right() - (width + gap) * count as f32 + gap;
    (0..count).map(|i| Rect::new(start + (width + gap) * i as f32, control.y, width, control.h)).collect()
}

impl App {
    pub(crate) fn https_conflict_choices(&self) -> Vec<crate::overlay::Pick> {
        [(t("Keep local configuration"), "local"), (t("Take remote configuration"), "remote")].into_iter()
            .map(|(label, value)| crate::overlay::Pick { label: label.into(), value: value.into(), ..Default::default() }).collect()
    }

    pub(crate) fn sync_conflict_open(&self) -> bool {
        self.overlay.as_ref().is_some_and(|o| o.kind == crate::overlay::OverlayKind::HttpsConflict)
    }

    pub(crate) fn offer_sync_conflict(&mut self) {
        if !self.sync_conflict_waiting || self.sync_view.status == Status::Syncing || !self.focused || !self.claim_prompt() { return; }
        self.sync_conflict_waiting = false;
        self.open_overlay(crate::overlay::OverlayKind::HttpsConflict);
        self.guard_prompt(crate::pointer::Owner::Overlay);
        self.dirty = true;
    }

    pub(crate) fn withdraw_sync_conflict(&mut self) {
        self.sync_conflict_waiting = false;
        if self.sync_conflict_open() { self.overlay = None; }
    }

    pub(crate) fn resolve_https_conflict(&mut self, value: &str) {
        let Some(conflict) = &self.sync_view.unresolved else { return };
        if self.sync_view.status == Status::Syncing {
            self.sync_conflict_waiting = true;
            return;
        }
        let op = if value == "local" { Operation::KeepLocal(conflict.tag.clone()) } else { Operation::Download(self.config.sync.name.clone()) };
        self.request_sync(op);
    }

    pub fn sync_token_saved(&mut self, result: Result<(), String>) {
        match result {
            Ok(()) => { self.toast(t("Sync token updated").into(), crate::app::TOAST); self.request_sync(Operation::List); }
            Err(error) => { self.sync_view.status = Status::Error(sync::Issue::Io(error)); self.dirty = true; }
        }
    }

    pub(crate) fn sync_settings_changed(&mut self) {
        self.withdraw_sync_conflict();
        self.sync_view.retarget();
        self.sync_view.status = Status::Idle;
        self.refresh_sync_rows();
    }

    pub(crate) fn refresh_sync_rows(&mut self) {
        for page in self.settings.iter_mut().chain(self.settings_stash.iter_mut()) {
            let sync = &mut page.sync;
            let old_backend = sync.backend;
            let old_ready = sync.ready;
            sync.backend = self.config.sync.backend;
            sync.ready = self.config.sync.ready();
            if sync.entries != self.sync_view.entries || old_backend != sync.backend || old_ready != sync.ready {
                let selected = page.current_item();
                let selected_name = selected.and_then(|item| match page.sync_row(item) {
                    Some(Row::Entry(index)) => Some(page.sync.entries[index].name.clone()),
                    _ => None,
                });
                let scroll = page.scroll;
                page.sync.entries.clone_from(&self.sync_view.entries);
                page.sync.delete = None;
                page.refilter();
                if page.editing.is_some() { continue; }
                if let Some(index) = page.shown.iter().position(|&item| {
                    if let Some(name) = &selected_name {
                        matches!(page.sync_row(item), Some(Row::Entry(index)) if page.sync.entries[index].name == *name)
                    } else { Some(item) == selected }
                }) {
                    page.selected = index;
                    page.scroll = scroll;
                }
            }
        }
    }

    pub(crate) fn sync_status_text(&self) -> String {
        let status = self.sync_state_text();
        if self.config.sync.backend == Backend::Off || !self.config.vault.encrypt_config { return status; }
        format!("{status} · {}", t("Snapshots are stored without encryption"))
    }

    fn sync_state_text(&self) -> String {
        if !self.config.sync.ready() {
            let refused = self.config.sync.backend == Backend::Https && !self.config.sync.url.trim().is_empty();
            return t(if refused { "The address must start with https://" } else { "Not set up" }).into();
        }
        let status = match &self.sync_view.status {
            Status::Syncing => t("Syncing…").into(),
            Status::Error(issue) => tf("Sync error: {error}", &[("error", &issue.message())]),
            Status::Synced(saved) => synced_at(*saved),
            Status::Idle if self.sync_view.unresolved.is_some() => tf("Sync error: {error}", &[("error", t("The remote configuration changed"))]),
            Status::Idle => self.sync_view.synced.map_or_else(|| t("Ready to sync").into(), synced_at),
        };
        let status = if self.config.sync.backend == Backend::Https { match &self.sync_view.status {
            Status::Error(_) => format!("⚠ {status}"), Status::Synced(_) => format!("✓ {status}"), _ => status,
        }} else { status };
        if let Some(name) = &self.sync_view.conflict {
            format!("{status} · {}", tf("Remote settings applied. Local settings saved as {name}.", &[("name", name)]))
        } else if !self.sync_view.git_conflicts.is_empty() {
            format!("{status} · {}", sync::git_conflict_message(&self.sync_view.git_conflicts))
        } else { status }
    }

    pub(crate) fn request_sync(&mut self, operation: Operation) {
        if self.config.sync.ready() && self.sync_view.status != Status::Syncing {
            self.push(Effect::ConfigSync(operation));
        }
    }

    pub(crate) fn refresh_sync_page(&mut self) {
        if self.settings.as_ref().is_some_and(|page: &SettingsPage| PAGES[page.page] == SYNC) {
            self.request_sync(Operation::List);
        }
    }

    pub(crate) fn sync_settings_key(&mut self, key: Key, mods: Mods) -> bool {
        let Some(page) = self.settings.as_mut() else { return false };
        let Some(row) = page.current_item().and_then(|item| page.sync_row(item)) else { return false };
        if mods != Mods::NONE { return false; }
        if page.editing.is_some() && !page.editing_current() { return false; }
        let editing = matches!(page.editing, Some(InlineEdit::NewSyncSnapshot(_)));
        let confirming = page.sync.confirming(row);
        let buttons = row.buttons(confirming, editing);
        let button = match key {
            Key::Escape if confirming => Button::Cancel,
            Key::Enter => buttons[if editing || confirming { 0 } else { page.sync.action.min(buttons.len() - 1) }],
            Key::Delete if !editing && !confirming && matches!(row, Row::Entry(_)) => Button::AskDelete,
            Key::Left | Key::Right if !editing && !confirming => {
                let index = page.sync.action.min(buttons.len() - 1);
                page.sync.action = if key == Key::Left { index.saturating_sub(1) } else { (index + 1).min(buttons.len() - 1) };
                return true;
            }
            _ if confirming => return true,
            _ => return false,
        };
        self.sync_settings_action(row, button);
        true
    }

    pub(crate) fn sync_settings_click(&mut self, item: Option<usize>, geometry: SettingRow, x: f32, y: f32, editing_same: bool) -> bool {
        let scale = self.ui();
        let Some(item) = item else { return false };
        let Some(page) = self.settings.as_ref() else { return false };
        let Some(row) = page.sync_row(item) else {
            if let Some(page) = self.settings.as_mut() { page.sync.delete = None; }
            return false;
        };
        let editing = editing_same && row == Row::New;
        let buttons = row.buttons(page.sync.confirming(row), editing);
        let clicked = button_rects(geometry.control, scale, buttons.len(), editing).iter().position(|rect| rect.contains(x, y));
        if !editing {
            self.commit_edit();
            if self.settings.as_ref().is_some_and(|p| p.editing.is_some()) { return true; }
        }
        if let Some(page) = self.settings.as_mut() {
            let Some(index) = page.shown.iter().position(|shown| *shown == item) else { return true };
            if page.sync_row(item) != Some(row) { return true; }
            page.selected = index;
            page.sync.action = clicked.unwrap_or(0);
            if !page.sync.confirming(row) { page.sync.delete = None; }
            page.notice = None;
        }
        if let Some(index) = clicked {
            self.sync_settings_action(row, buttons[index]);
        }
        true
    }

    pub(crate) fn sync_button_enabled(&self, button: Button) -> bool {
        button == Button::Cancel || self.sync_view.status != Status::Syncing && (!self.config.read_only() || button == Button::Refresh)
    }

    fn sync_settings_action(&mut self, row: Row, button: Button) {
        if button == Button::Refresh {
            return self.request_sync(Operation::List);
        }
        if button == Button::Cancel {
            if let Some(page) = self.settings.as_mut() {
                page.sync.delete = None;
                page.sync.action = 0;
            }
            return;
        }
        if self.config.read_only() { return self.warn_read_only_config(); }
        if self.sync_view.status == Status::Syncing { return; }
        let Some(page) = self.settings.as_mut() else { return };
        let request = match (row, button) {
            (Row::Https, Button::Download) => Operation::Download(self.config.sync.name.clone()),
            (Row::Https, Button::Upload) => Operation::Upload { name: self.config.sync.name.clone(), new: false },
            (Row::Https, Button::Token) => { self.open_vault_dialog(crate::vault_settings::DialogKind::SyncToken(self.config.sync.url.clone())); return; }
            (Row::New, Button::New) => {
                page.editing = Some(InlineEdit::NewSyncSnapshot(String::new()));
                page.notice = None;
                return;
            }
            (Row::New, Button::Upload) => {
                let Some(InlineEdit::NewSyncSnapshot(name)) = &page.editing else { return };
                let name = name.trim().to_owned();
                if !sync::valid_name(&name) || page.sync.entries.iter().any(|entry| entry.name.eq_ignore_ascii_case(&name)) {
                    let issue = if sync::valid_name(&name) { sync::Issue::Exists } else { sync::Issue::Name };
                    page.notice = Some(issue.message());
                    return;
                }
                page.editing = None;
                Operation::Upload { name, new: true }
            }
            (Row::Entry(index), button) => {
                let Some(entry) = page.sync.entries.get(index) else { return };
                let name = entry.name.clone();
                match button {
                    Button::Download => Operation::Download(name),
                    Button::Upload => Operation::Upload { name, new: false },
                    Button::AskDelete => {
                        page.sync.delete = Some(name);
                        return;
                    }
                    Button::Delete if page.sync.confirming(row) => {
                        page.sync.delete = None;
                        page.sync.action = 0;
                        Operation::Delete(name)
                    }
                    _ => return,
                }
            }
            _ => return,
        };
        self.request_sync(request);
    }
}

fn synced_at(seconds: u64) -> String {
    let hours = seconds / 3600 % 24;
    let minutes = seconds / 60 % 60;
    tf("Synced at {time} UTC", &[("time", &format!("{hours:02}:{minutes:02}"))])
}
