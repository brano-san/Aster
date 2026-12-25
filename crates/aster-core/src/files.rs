use crate::app::{App, Effect};
use aster_proto::download::Collision;
use crate::input::{Key, Mods};
use crate::panes::PaneId;
use aster_gfx::render::Rect;
use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Instant;

pub use aster_proto::remote_file::FileEntry;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileRequest {
    List { id: u64, paths: Vec<String> },
    OpenLink { id: u64, path: String },
    Download { id: u64, remote: String, choice: Collision },
    View { remote: String, preview: bool, target: Option<PaneId> },
    Upload { id: u64, local: PathBuf, dir: String, choice: Collision },
    PasteImage { id: u64, local: PathBuf },
    Mkdir(String),
    Remove { path: String, dir: bool },
    Rename { from: String, to: String },
    Edit { id: u64, remote: String },
    Chmod { path: String, mode: u32, recursive: bool },
    Cancel(u64),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileReply {
    Listing { id: u64, path: String, entries: Vec<FileEntry> },
    LinkFile { id: u64, path: String },
    NavigationFailed { id: u64, error: String },
    Progress { id: u64, done: u64, total: u64 },
    Downloaded { id: u64, local: PathBuf },
    Collision { id: u64, path: String, replaceable: bool },
    Viewed { remote: String, target: Option<PaneId>, result: Result<std::sync::Arc<crate::file_viewer::Document>, String> },
    Uploaded { id: u64, remote: String },
    Changed { dir: String },
    Editing { id: u64, local: PathBuf },
    Saved { id: u64, remote: String },
    SaveFailed { id: u64, error: String },
    Failed { id: Option<u64>, error: String },
}

impl FileRequest {
    pub fn failure(&self, error: String) -> FileReply {
        match self {
            Self::View { remote, target, .. } => FileReply::Viewed { remote: remote.clone(), target: *target, result: Err(error) },
            Self::List { id, .. } | Self::OpenLink { id, .. } => FileReply::NavigationFailed { id: *id, error },
            Self::Download { id, .. } | Self::Upload { id, .. } | Self::PasteImage { id, .. } | Self::Edit { id, .. } | Self::Cancel(id) => FileReply::Failed { id: Some(*id), error },
            _ => FileReply::Failed { id: None, error },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransferState {
    Running,
    Editing { saves: u32 },
    Done(String),
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Transfer {
    pub id: u64,
    pub pane: PaneId,
    pub name: String,
    pub upload: bool,
    pub edit: bool,
    pub done: u64,
    pub total: u64,
    pub state: TransferState,
    pub local: Option<PathBuf>,
    pub host: String,
    pub bytes_per_second: u64,
    paste_session: Option<u64>,
    sample_at: Instant,
    sample_bytes: u64,
    cancel_pending: bool,
    batch: Option<u64>,
    retry: Option<FileRequest>,
    conflict: Option<(String, bool)>,
    choice: Collision,
}

impl Transfer {
    pub(crate) fn active(&self) -> bool {
        matches!(self.state, TransferState::Running | TransferState::Editing { .. })
    }

    fn progress(&mut self, done: u64, total: u64, now: Instant) {
        let elapsed = now.saturating_duration_since(self.sample_at).as_secs_f64();
        if elapsed >= 0.25 {
            self.bytes_per_second = (done.saturating_sub(self.sample_bytes) as f64 / elapsed) as u64;
            self.sample_at = now;
            self.sample_bytes = done;
        }
        self.done = done;
        self.total = total;
    }

    pub(crate) fn description(&self) -> String {
        use crate::i18n::{t, tf};
        match &self.state {
            TransferState::Running if self.total == 0 && self.done == 0 => t("Preparing…").into(),
            TransferState::Running if self.total == 0 => {
                let done = human_size(self.done);
                if self.bytes_per_second == 0 { return done; }
                tf("{done}  ·  {speed}/s", &[("done", &done), ("speed", &human_size(self.bytes_per_second))])
            }
            TransferState::Running => {
                let left = human_size(self.total.saturating_sub(self.done));
                let done = human_size(self.done);
                let total = human_size(self.total);
                if self.bytes_per_second == 0 {
                    tf("{done} of {total}  ·  {left} left", &[("done", &done), ("total", &total), ("left", &left)])
                } else {
                    let speed = human_size(self.bytes_per_second);
                    tf("{done} of {total}  ·  {left} left  ·  {speed}/s", &[("done", &done), ("total", &total), ("left", &left), ("speed", &speed)])
                }
            }
            TransferState::Editing { saves } => tf("editing locally  ·  saved {saves} times", &[("saves", &saves.to_string())]),
            TransferState::Done(message) | TransferState::Failed(message) => message.clone(),
        }
    }

    pub(crate) fn action_label(&self) -> &'static str {
        use crate::i18n::t;
        if self.active() && self.cancel_pending { return t("Cancelling…"); }
        match &self.state {
            TransferState::Running => t("Cancel"),
            TransferState::Editing { .. } => t("Stop"),
            TransferState::Done(_) if self.local.is_some() => t("Show file"),
            _ => t("Dismiss"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Prompt {
    NewFolder(String),
    Rename { from: String, text: String },
    Delete { name: String, dir: bool },
    GoTo(String),
    Upload(String),
    Chmod { name: String, dir: bool, text: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortColumn { Name, Permissions, Size, Modified }

#[derive(Clone, Debug, PartialEq)]
pub struct FilesPage {
    pub sort: SortColumn,
    pub descending: bool,
    pub(crate) history_collapsed: bool,
    history_closed: bool,
    pub(crate) crumb_widths: Vec<f32>,
    pub pane: PaneId,
    pub host: String,
    pub path: String,
    pub entries: Vec<FileEntry>,
    names: Vec<Option<Box<str>>>,
    deferred_keys: bool,
    pub query: String,
    pub shown: Vec<usize>,
    pub selected: usize,
    selection: Option<std::collections::BTreeSet<usize>>,
    anchor: Option<usize>,
    pub scroll: f32,
    pub loading: bool,
    pub error: Option<String>,
    pub prompt: Option<Prompt>,
    pub crumb: Option<usize>,
    pending: Option<u64>,
    preview: Option<(u64, String)>,
    deferred_refresh: HashSet<String>,
}

pub const UP: &str = "..";

pub use aster_proto::remote_path::{join, parent};

pub fn permissions(mode: u32) -> String {
    let bits = ['r', 'w', 'x', 'r', 'w', 'x', 'r', 'w', 'x'];
    (0..9).map(|i| if mode & (0o400 >> i) != 0 { bits[i] } else { '-' }).collect()
}

pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["{size} B", "{size} KB", "{size} MB", "{size} GB", "{size} TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    let size = if unit > 0 && value < 10.0 { crate::i18n::one_decimal(value) } else { format!("{value:.0}") };
    crate::i18n::tf(UNITS[unit], &[("size", &size)])
}

pub(crate) fn utc_date_parts(seconds: u64) -> (i64, i64, i64) {
    let days = (seconds / 86_400) as i64 + 719_468;
    let era = days / 146_097;
    let day_of_era = days % 146_097;
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 { month_index + 3 } else { month_index - 9 };
    let year = era * 400 + year_of_era + i64::from(month <= 2);
    (year, month, day)
}

pub fn date(secs: u64) -> String {
    let (year, month, day) = utc_date_parts(secs);
    if crate::i18n::language() == "ru" { format!("{day:02}.{month:02}.{year:04}") } else { format!("{year:04}-{month:02}-{day:02}") }
}

fn lowercase_keys(entries: &[FileEntry]) -> Vec<Option<Box<str>>> {
    let mut keys = Vec::new();
    for (i, entry) in entries.iter().enumerate() {
        let name = &entry.name;
        if name.is_ascii() {
            if !name.bytes().any(|b| b.is_ascii_uppercase()) { continue; }
        } else if name.chars().all(|c| c.to_lowercase().eq(std::iter::once(c))) {
            continue;
        }
        if keys.is_empty() { keys.resize_with(entries.len(), || None); }
        keys[i] = Some(name.to_lowercase().into_boxed_str());
    }
    keys
}

fn name_key<'a>(keys: &'a [Option<Box<str>>], entries: &'a [FileEntry], i: usize) -> &'a str {
    keys.get(i).and_then(Option::as_deref).unwrap_or(&entries[i].name)
}

impl FilesPage {
    fn prepare_names(&mut self) {
        if std::mem::take(&mut self.deferred_keys) { self.names = lowercase_keys(&self.entries); }
    }

    fn sort_entries(&mut self) {
        if self.sort == SortColumn::Name && !self.descending && self.deferred_keys &&
            self.entries.iter().all(|e| e.name.is_ascii()) && self.entries.is_sorted_by(|a, b| {
                b.dir.cmp(&a.dir)
                    .then_with(|| a.name.bytes().map(|c| c.to_ascii_lowercase()).cmp(b.name.bytes().map(|c| c.to_ascii_lowercase())))
                    .then_with(|| a.name.cmp(&b.name)).is_le()
            }) { return; }
        self.prepare_names();
        let (column, descending) = (self.sort, self.descending);
        let key = |i: usize| {
            let e = &self.entries[i];
            let value = match column {
                SortColumn::Name => None,
                SortColumn::Permissions => e.mode.map(|mode| u64::from(mode & 0o7777)),
                SortColumn::Size => Some(e.size),
                SortColumn::Modified => e.modified,
            };
            (!e.dir, value, name_key(&self.names, &self.entries, i), &e.name)
        };
        if !descending && (0..self.entries.len()).is_sorted_by_key(key) { return; }
        let mut order: Vec<_> = (0..self.entries.len()).collect();
        order.sort_by_key(|&i| key(i));
        for i in 0..order.len() {
            let mut here = i;
            while order[here] != i {
                let next = order[here];
                self.entries.swap(here, next);
                if !self.names.is_empty() { self.names.swap(here, next); }
                order[here] = here;
                here = next;
            }
            order[here] = here;
        }
        if descending {
            let split = self.entries.partition_point(|entry| entry.dir);
            self.entries[..split].reverse();
            self.entries[split..].reverse();
            if !self.names.is_empty() {
                self.names[..split].reverse();
                self.names[split..].reverse();
            }
        }
    }

    fn sort_by(&mut self, column: SortColumn) {
        let name = self.entry(self.selected).map(|entry| entry.name.clone());
        let selected = self.selection.as_ref().map(|rows| rows.iter().filter_map(|&i| self.entry(i).map(|e| e.name.clone())).collect::<HashSet<_>>());
        self.descending = self.sort == column && !self.descending;
        self.sort = column;
        self.sort_entries();
        self.refilter();
        if let Some(name) = name {
            self.selected = (0..self.rows()).find(|&r| self.entry(r).is_some_and(|e| e.name == name)).unwrap_or(0);
        }
        if let Some(names) = selected {
            self.selection = Some((0..self.rows()).filter(|&r| self.entry(r).is_some_and(|e| names.contains(&e.name))).collect());
        }
    }

    pub fn new(pane: PaneId, host: String) -> Self {
        Self { sort: SortColumn::Name, descending: false, history_collapsed: false, history_closed: false, crumb_widths: Vec::new(), pane, host, path: String::new(), entries: Vec::new(), names: Vec::new(), deferred_keys: false, query: String::new(), shown: Vec::new(), selected: 0, selection: None, anchor: None, scroll: 0.0, loading: true, error: None, prompt: None, crumb: None, pending: None, preview: None, deferred_refresh: HashSet::new() }
    }

    fn take_deferred_refresh(&mut self) -> Option<String> {
        let refresh = self.deferred_refresh.contains(&self.path);
        self.deferred_refresh.clear();
        refresh.then(|| self.path.clone())
    }

    pub fn with_up(&self) -> bool {
        !self.path.is_empty() && self.path != "/" && self.query.is_empty()
    }

    pub(crate) fn refilter(&mut self) {
        let q = self.query.to_lowercase();
        if !q.is_empty() { self.prepare_names(); }
        self.shown.clear();
        self.shown.extend((0..self.entries.len()).filter(|&i| q.is_empty() || name_key(&self.names, &self.entries, i).contains(&q)));
        self.selected = 0;
        self.selection = None;
        self.anchor = None;
        self.scroll = 0.0;
    }

    pub fn rows(&self) -> usize {
        self.shown.len() + usize::from(self.with_up())
    }

    pub fn entry(&self, row: usize) -> Option<&FileEntry> {
        let index = if self.with_up() { row.checked_sub(1)? } else { row };
        self.shown.get(index).map(|&i| &self.entries[i])
    }

    pub fn is_up(&self, row: usize) -> bool {
        self.with_up() && row == 0
    }

    pub(crate) fn selected_row(&self, row: usize) -> bool {
        self.selection.as_ref().map_or(row == self.selected, |rows| rows.contains(&row))
    }

    fn select_row(&mut self, row: usize, mods: Mods) {
        if mods.shift {
            let anchor = *self.anchor.get_or_insert(self.selected);
            let range = anchor.min(row)..=anchor.max(row);
            if mods.ctrl { self.selection.get_or_insert_with(Default::default).extend(range); }
            else { self.selection = Some(range.collect()); }
        } else if mods.ctrl {
            let rows = self.selection.get_or_insert_with(|| [self.selected].into_iter().collect());
            if !rows.remove(&row) { rows.insert(row); }
            self.anchor = Some(row);
        } else {
            self.selection = None;
            self.anchor = Some(row);
        }
        self.selected = row;
    }

    fn selected_paths(&self) -> Vec<String> {
        (0..self.rows()).filter(|row| self.selected_row(*row)).filter_map(|row| self.entry(row)).map(|e| join(&self.path, &e.name)).collect()
    }

    fn step(&mut self, delta: isize, mods: Mods) {
        let n = self.rows();
        if n == 0 {
            return;
        }
        self.select_row((self.selected as isize + delta).clamp(0, n as isize - 1) as usize, mods);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Breadcrumb {
    pub label: String,
    pub path: String,
}

pub fn breadcrumbs(path: &str) -> Vec<Breadcrumb> {
    let mut result = Vec::new();
    let mut prefix = String::new();
    if path.starts_with('/') {
        prefix.push('/');
        result.push(Breadcrumb { label: prefix.clone(), path: prefix.clone() });
    }
    for label in path.split('/').filter(|part| !part.is_empty()) {
        prefix = join(&prefix, label);
        result.push(Breadcrumb { label: label.to_owned(), path: prefix.clone() });
    }
    result
}

pub const ROW_H: f32 = 30.0;
pub const TRANSFER_H: f32 = 30.0;
pub const MAX_TRANSFERS: usize = 4;

#[derive(Clone, Debug, PartialEq)]
pub struct FilesGeometry {
    pub columns: [(SortColumn, Rect); 4],
    pub history: Option<[Rect; 3]>,
    pub title: Rect,
    pub close: Rect,
    pub path: Rect,
    pub crumbs: Vec<(usize, Breadcrumb, Rect)>,
    pub shell_directory: Option<Rect>,
    pub transfer_button: Rect,
    pub filter: Rect,
    pub list: Rect,
    pub rows: Vec<(usize, Rect)>,
    pub height: f32,
    pub(crate) scroll: f32,
    pub transfers: Vec<(u64, Rect)>,
    pub hint: Rect,
}

impl FilesGeometry {
    pub(crate) fn present_rows(&mut self, scale: f32, rows: usize, scroll: f32) {
        if self.scroll.round() != scroll.round() {
            self.rows = visible_rows(self.list, scale, rows, scroll);
        }
    }
}

pub(crate) fn visible_rows(list: Rect, s: f32, count: usize, scroll: f32) -> Vec<(usize, Rect)> {
    let rh = (ROW_H * s).round().max(1.0);
    let first = (scroll.round() / rh).floor() as usize;
    let end = (((scroll.round() + list.h) / rh).ceil() as usize).min(count);
    #[cfg(test)]
    crate::settings::record_list_work(end.saturating_sub(first), 0);
    (first..end).map(|r| (r, Rect::new(list.x, list.y + r as f32 * rh - scroll.round(), list.w, rh))).collect()
}

pub fn geometry(content: Rect, s: f32, page: &FilesPage, transfers: &[&Transfer], shell_directory: bool) -> FilesGeometry {
    let width = (980.0 * s).min(content.w - 32.0 * s).max(240.0 * s).round();
    let x = (content.x + (content.w - width) / 2.0).round();
    let top = content.y + (14.0 * s).round();
    let header_h = (34.0 * s).round();
    let close = Rect::new(x + width - header_h, top, header_h, header_h);
    let gap = (6.0 * s).round();
    let button_w = (110.0 * s).min((width - header_h - 3.0 * gap) * 0.36).round();
    let transfer_button = Rect::new(close.x - button_w - gap, top, button_w, header_h);
    let shell_directory = shell_directory.then(|| Rect::new(transfer_button.x - button_w - gap, top, button_w, header_h));
    let title = Rect::new(x, top, (shell_directory.unwrap_or(transfer_button).x - gap - x).max(0.0), header_h);
    let bar_y = top + header_h + (8.0 * s).round();
    let bar_h = (32.0 * s).round();
    let filter_w = (220.0 * s).min(width * 0.35).round();
    let filter = Rect::new(x + width - filter_w, bar_y, filter_w, bar_h);
    let path = Rect::new(x, bar_y, (width - filter_w - 8.0 * s).max(0.0), bar_h);
    let crumbs = breadcrumb_geometry(path, s, page);
    let hint_h = (40.0 * s).round();
    let hint = Rect::new(x, content.bottom() - hint_h - (6.0 * s).round(), width, hint_h);
    let columns_y = bar_y + bar_h + gap;
    let heading = (28.0 * s).round();
    let mut left = x;
    let detail = ((width - 100.0 * s) / 3.0).clamp(0.0, 110.0 * s).floor();
    let columns = [SortColumn::Name, SortColumn::Permissions, SortColumn::Size, SortColumn::Modified].map(|column| {
        let w = if column == SortColumn::Name { width - 3.0 * detail } else { detail };
        let cell = Rect::new(left, columns_y, w, heading);
        left += w;
        (column, cell)
    });
    let list_top = columns_y + heading + 2.0 * s;
    let th = (TRANSFER_H * s).round();
    let capacity = ((hint.y - list_top - heading - ROW_H * s - gap) / th).floor() as usize;
    let header = !page.history_closed && !transfers.is_empty() && hint.y - list_top > heading + gap;
    let shown = if !header || page.history_collapsed { 0 } else { transfers.len().min(MAX_TRANSFERS).min(capacity) };
    let transfers_top = hint.y - shown as f32 * th - if header { heading } else { 0.0 };
    let transfer_rects = transfers.iter().take(shown).enumerate().map(|(k, t)| (t.id, Rect::new(x, transfers_top + heading + k as f32 * th, width, th))).collect();
    let history = header.then(|| {
        let close = Rect::new(x + width - heading, transfers_top, heading, heading);
        let clear = Rect::new(close.x - 86.0 * s, transfers_top, 86.0 * s, heading);
        [Rect::new(x, transfers_top, clear.x - x, heading), clear, close]
    });
    let list = Rect::new(x, list_top, width, (transfers_top - list_top - 6.0 * s).max(0.0));
    let rh = (ROW_H * s).round();
    let height = page.rows() as f32 * rh;
    let scroll = page.scroll.clamp(0.0, (height - list.h).max(0.0));
    let rows = visible_rows(list, s, page.rows(), scroll);
    FilesGeometry { columns, history, title, close, path, crumbs, shell_directory, transfer_button, filter, list, rows, height, scroll, transfers: transfer_rects, hint }
}

fn breadcrumb_geometry(path: Rect, s: f32, page: &FilesPage) -> Vec<(usize, Breadcrumb, Rect)> {
    if page.prompt.is_some() {
        return Vec::new();
    }
    let crumbs = breadcrumbs(&page.path);
    let Some(last) = crumbs.len().checked_sub(1) else { return Vec::new() };
    let focus = page.crumb.unwrap_or(last).min(last);
    let gap = (5.0 * s).round();
    let inner = path.inset(gap, gap);
    let width = |i: usize| (page.crumb_widths.get(i).copied().unwrap_or_else(|| 10.0 * s * crumbs[i].label.chars().count() as f32) + 14.0 * s).ceil().min(inner.w);
    let mut start = focus;
    let mut end = focus + 1;
    let mut remaining = inner.w - width(focus);
    while end < crumbs.len() && remaining >= gap + width(end) {
        remaining -= gap + width(end);
        end += 1;
    }
    while start > 0 && remaining >= gap + width(start - 1) {
        start -= 1;
        remaining -= gap + width(start);
    }
    let mut x = inner.x + if start > 0 { remaining.min(18.0 * s) } else { 0.0 };
    (start..end).map(|i| {
        let w = width(i);
        let rect = Rect::new(x, inner.y, w, inner.h);
        x += w + gap;
        (i, crumbs[i].clone(), rect)
    }).collect()
}

#[derive(Default)]
pub(crate) struct TransfersPanel {
    selected: Option<u64>,
    scroll: usize,
    action_focused: bool,
}

pub(crate) struct TransfersGeometry {
    pub frame: Rect,
    pub title: Rect,
    pub close: Rect,
    pub list: Rect,
    pub rows: Vec<TransferRow>,
    pub hint: Rect,
    capacity: usize,
}

pub(crate) struct TransferRow {
    pub id: u64,
    pub details: Rect,
    pub source: Rect,
    pub action: Rect,
}

impl App {
    pub(crate) fn transfer_progress(&self, index: usize) -> Option<aster_vt::Progress> {
        use aster_vt::{Progress, ProgressState};
        let tab = self.tabs.get(index)?;
        let transfer = self.transfers.first_active(|pane| tab.root.contains(pane))?;
        Some(if transfer.total == 0 || transfer.done == 0 {
            Progress { state: ProgressState::Indeterminate, percent: 0 }
        } else {
            Progress { state: ProgressState::Normal, percent: (u128::from(transfer.done) * 100 / u128::from(transfer.total)).clamp(1, 100) as u8 }
        })
    }

    fn transfer_panel(&self) -> Option<&TransfersPanel> {
        self.panes.get(&self.focused_pane()?)?.sftp_transfers.as_ref()
    }

    fn transfer_panel_mut(&mut self) -> Option<&mut TransfersPanel> {
        let pane = self.focused_pane()?;
        self.panes.get_mut(&pane)?.sftp_transfers.as_mut()
    }

    pub(crate) fn global_transfers_open(&self) -> bool {
        self.transfer_panel().is_some()
    }

    pub(crate) fn toggle_global_transfers(&mut self) {
        let Some(pane) = self.focused_pane() else { return };
        let panel = if !self.global_transfers_open() {
            self.overlay = None;
            Some(TransfersPanel { selected: self.global_transfer_ids().first().copied(), ..Default::default() })
        } else {
            None
        };
        if let Some(p) = self.panes.get_mut(&pane) { p.sftp_transfers = panel; }
        self.dirty = true;
    }

    fn global_transfer_ids(&self) -> Vec<u64> {
        let transfers = self.transfers.iter().rev();
        transfers.clone().filter(|t| t.active()).chain(transfers.filter(|t| !t.active())).map(|t| t.id).collect()
    }

    pub(crate) fn global_transfer_geometry(&self) -> Option<TransfersGeometry> {
        let panel = self.transfer_panel()?;
        let content = self.chrome.content;
        let s = self.ui();
        let margin = (12.0 * s).round();
        let padding = (14.0 * s).round();
        let width = (800.0 * s).min((content.w - 2.0 * margin).max(0.0)).round();
        let row_h = (49.0 * s).round().max(1.0);
        let header = (32.0 * s).round();
        let footer = (24.0 * s).round();
        let ids = self.global_transfer_ids();
        let height = (2.0 * padding + header + footer + ids.len().clamp(2, 10) as f32 * row_h)
            .min((content.h - 2.0 * margin).max(0.0));
        let frame = Rect::new((content.x + (content.w - width) / 2.0).round(), (content.y + (content.h - height) / 2.0).round(), width, height);
        let inside = frame.inset(padding, padding);
        let close = Rect::new(inside.right() - header, inside.y, header, header);
        let title = Rect::new(inside.x, inside.y, (inside.w - header).max(0.0), header);
        let list = Rect::new(inside.x, title.bottom(), inside.w, (inside.h - header - footer).max(0.0));
        let hint = Rect::new(inside.x, list.bottom(), inside.w, footer);
        let capacity = (list.h / row_h) as usize;
        let skip = panel.scroll.min(ids.len().saturating_sub(capacity));
        let button_w = (92.0 * s).min(inside.w * 0.23).round();
        let rows = ids.into_iter().skip(skip).take(capacity).enumerate().map(|(i, id)| {
            let row = Rect::new(list.x, list.y + i as f32 * row_h, list.w, row_h);
            let button_h = (28.0 * s).round();
            let action = Rect::new(row.right() - button_w, row.y + (row_h - button_h) / 2.0, button_w, button_h);
            let source = Rect::new(action.x - margin - button_w, action.y, button_w, button_h);
            let details = Rect::new(row.x, row.y, (source.x - row.x - margin).max(0.0), row.h);
            TransferRow { id, details, source, action }
        }).collect();
        Some(TransfersGeometry { frame, title, close, list, rows, hint, capacity })
    }

    pub(crate) fn global_transfer_selected(&self) -> Option<u64> {
        self.transfer_panel()?.selected.filter(|id| self.transfers.get(*id).is_some())
            .or_else(|| self.global_transfer_ids().first().copied())
    }

    pub(crate) fn transfer_action_focused(&self) -> bool {
        self.transfer_panel().is_some_and(|panel| panel.action_focused)
    }

    pub(crate) fn global_transfers_key(&mut self, key: Key) {
        let ids = self.global_transfer_ids();
        let current = self.global_transfer_selected();
        let from = current.and_then(|id| ids.iter().position(|&i| i == id)).unwrap_or(0);
        self.dirty = true;
        let to = match key {
            Key::Escape => return self.toggle_global_transfers(),
            Key::Tab => {
                if let Some(panel) = self.transfer_panel_mut() { panel.action_focused = !panel.action_focused; }
                return;
            }
            Key::Enter if self.transfer_action_focused() => {
                if let Some(id) = current { self.transfer_action(id); }
                return;
            }
            Key::Enter => {
                if let Some(id) = current { self.open_transfer_tab(id); }
                return;
            }
            Key::Delete => {
                if let Some(id) = current.filter(|id| self.transfers.get(*id).is_some_and(|t| t.active() || t.local.is_none())) {
                    self.transfer_action(id);
                }
                return;
            }
            Key::Up => from.saturating_sub(1),
            Key::Down => from.saturating_add(1),
            Key::PageUp => from.saturating_sub(8),
            Key::PageDown => from.saturating_add(8),
            Key::Home => 0,
            Key::End => ids.len().saturating_sub(1),
            _ => return,
        }.min(ids.len().saturating_sub(1));
        let capacity = self.global_transfer_geometry().map_or(1, |geo| geo.capacity.max(1));
        if let Some(panel) = self.transfer_panel_mut() {
            panel.selected = ids.get(to).copied();
            panel.scroll = panel.scroll.clamp(to.saturating_sub(capacity - 1), to);
        }
    }

    pub(crate) fn global_transfers_click(&mut self, x: f32, y: f32) {
        if let Some(index) = self.chrome.tabs.iter().position(|tab| tab.rect.contains(x, y)) {
            return self.activate(index);
        }
        let Some(geo) = self.global_transfer_geometry() else { return };
        if geo.close.contains(x, y) || !geo.frame.contains(x, y) {
            return self.toggle_global_transfers();
        }
        let Some(row) = geo.rows.iter().find(|r| r.details.contains(x, y) || r.source.contains(x, y) || r.action.contains(x, y)) else { return };
        if let Some(panel) = self.transfer_panel_mut() {
            panel.selected = Some(row.id);
            panel.action_focused = row.action.contains(x, y);
        }
        if row.source.contains(x, y) {
            self.open_transfer_tab(row.id);
        } else if row.action.contains(x, y) {
            self.transfer_action(row.id);
        }
        self.dirty = true;
    }

    pub(crate) fn global_transfers_wheel(&mut self, dy: f32) {
        let Some(geo) = self.global_transfer_geometry() else { return };
        let maximum = self.transfers.len().saturating_sub(geo.capacity);
        if let Some(panel) = self.transfer_panel_mut() {
            panel.scroll = if dy > 0.0 { panel.scroll.saturating_sub(3) } else { panel.scroll.saturating_add(3) }.min(maximum);
            self.dirty = true;
        }
    }

    fn open_transfer_tab(&mut self, id: u64) {
        let Some(pane) = self.transfers.get(id).map(|t| t.pane) else { return };
        let Some(index) = self.tabs.iter().position(|tab| tab.root.contains(pane)) else { return };
        self.close_files();
        self.toggle_global_transfers();
        self.activate(index);
        if self.tabs[index].zoomed != Some(pane) {
            self.tabs[index].zoomed = None;
        }
        self.focus_pane(pane);
    }

    fn transfer_action(&mut self, id: u64) {
        let Some(t) = self.transfers.get_mut(id) else { return };
        if t.conflict.is_some() {
            self.resolve_transfer_conflict(id, Collision::Skip);
            return;
        }
        if t.active() {
            if t.cancel_pending { return; }
            t.cancel_pending = true;
            let pane = t.pane;
            self.request(pane, FileRequest::Cancel(id));
        } else if let (TransferState::Done(_), Some(local)) = (&t.state, &t.local) {
            let path = local.clone();
            self.push(Effect::RevealFile(path));
        } else {
            self.transfers.dismiss(id);
        }
    }

    fn finish_transfer(&mut self, id: u64) {
        let Some(row) = self.transfers.get_mut(id).filter(|row| !row.active()) else { return };
        row.conflict = None;
        row.retry = None;
        row.cancel_pending = false;
        self.transfers.finish(id);
        if self.overlay.as_ref().is_some_and(|o| o.kind == crate::overlay::OverlayKind::TransferCollision(id)) {
            self.overlay = None;
            self.dirty = true;
        }
    }

    pub(crate) fn end_file_transfers(&mut self, pane: PaneId) {
        let active: Vec<_> = self.transfers.iter().filter(|t| t.pane == pane && t.active()).map(|t| t.id).collect();
        let mut editing = Vec::new();
        for id in active {
            let transfer = self.transfers.get_mut(id).unwrap();
            if matches!(transfer.state, TransferState::Editing { .. }) && !transfer.cancel_pending { editing.extend(transfer.local.clone()); }
            transfer.state = TransferState::Failed(crate::i18n::t("the connection is closed").into());
            self.finish_transfer(id);
        }
        let message = match editing.as_slice() {
            [] => return,
            [local] => crate::i18n::tf("The connection is closed: changes to {file} are no longer uploaded. The local copy is {path}", &[("file", local.file_name().unwrap_or_default().to_string_lossy().as_ref()), ("path", &local.display().to_string())]),
            [local, ..] => crate::i18n::tf("The connection is closed: changes to {count} files are no longer uploaded. The local copies are in {path}", &[("count", &editing.len().to_string()), ("path", &local.ancestors().nth(2).unwrap_or(local).display().to_string())]),
        };
        self.toast(message, std::time::Duration::from_secs(8));
    }
}

impl App {
    #[cfg(test)]
    pub(crate) fn files_open(&self) -> bool {
        self.files.is_some()
    }

    pub fn files_page(&self) -> Option<&FilesPage> {
        self.files.as_ref()
    }

    pub fn transfers_of(&self, pane: PaneId) -> Vec<&Transfer> {
        self.transfers.iter().rev().filter(|t| t.pane == pane).collect()
    }

    fn presented_files(&self) -> Option<FilesGeometry> {
        let mut geo = self.files_geometry()?;
        let scroll = self.list_motion.files.presented(geo.scroll, (geo.height - geo.list.h).max(0.0));
        geo.present_rows(self.ui(), self.files.as_ref()?.rows(), scroll);
        Some(geo)
    }

    pub fn files_geometry(&self) -> Option<FilesGeometry> {
        let page = self.files.as_ref()?;
        Some(geometry(self.chrome.content, self.ui(), page, &self.transfers_of(page.pane), self.shell_directory(page.pane).is_some()))
    }

    pub(crate) fn can_browse(&self, pane: PaneId) -> bool {
        self.panes.get(&pane).is_some_and(|p| p.profile.ssh.is_some() && p.exited.is_none() &&
            !self.ssh_auth.contains_key(&pane) && (p.files_only || self.config.ssh.client == crate::config::SshClient::Native && self.ssh_forwards.contains_key(&pane)))
    }

    pub(crate) fn sync_files_only(&mut self) {
        let focused = self.focused_pane();
        if self.files.as_ref().is_some_and(|page| Some(page.pane) != focused && self.panes.get(&page.pane).is_some_and(|p| p.files_only)) {
            self.close_files();
        }
        if self.overlay.is_none() && self.files.is_none() && focused.and_then(|id| self.panes.get(&id)).is_some_and(|p| p.files_only && p.exited.is_none()) {
            self.open_files();
        }
    }

    pub(crate) fn open_files(&mut self) {
        let Some(pane) = self.focused_pane().filter(|p| self.can_browse(*p)) else { return };
        let host = self.panes.get(&pane).and_then(|p| p.profile.ssh.clone()).unwrap_or_default();
        self.overlay = None;
        self.settings = None;
        let mut paths = Vec::with_capacity(3);
        if let Some(last) = self.last_dirs.get(&pane) { paths.push(last.clone()); }
        if let Some(cwd) = self.shell_directory(pane).filter(|path| !paths.contains(path)) { paths.push(cwd); }
        paths.push(String::new());
        self.panel_motion.closed_files = None;
        self.list_motion.files = Default::default();
        self.files = Some(FilesPage::new(pane, host));
        self.request_navigation(|id| FileRequest::List { id, paths });
    }

    pub(crate) fn close_files(&mut self) {
        if let Some(page) = self.files.take() {
            self.panel_motion.closed_files = Some(page);
        }
        self.dirty = true;
    }

    fn request(&mut self, pane: PaneId, request: FileRequest) {
        self.push(Effect::Files { pane, request });
    }

    fn browse(&mut self, path: String) {
        self.request_navigation(|id| FileRequest::List { id, paths: vec![path] });
    }

    pub(crate) fn shell_directory(&self, pane: PaneId) -> Option<String> {
        self.terminal(pane)?.lock().reported_cwd()
            .filter(|path| path.starts_with('/') && !path.chars().any(char::is_control))
            .map(str::to_owned)
    }

    fn browse_shell(&mut self) {
        if let Some(path) = self.files.as_ref().and_then(|page| self.shell_directory(page.pane)) {
            self.browse(path);
        }
    }

    fn request_navigation(&mut self, request: impl FnOnce(u64) -> FileRequest) {
        let id = self.next_id();
        let Some(page) = self.files.as_mut() else { return };
        page.preview = None;
        page.pending = Some(id);
        page.loading = true;
        page.error = None;
        page.prompt = None;
        page.crumb = None;
        let pane = page.pane;
        self.request(pane, request(id));
        self.dirty = true;
    }

    fn next_id(&mut self) -> u64 {
        self.transfer_seq.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    }

    pub(crate) fn upload(&mut self, local: PathBuf) {
        self.start_upload(local, None);
    }

    pub(crate) fn upload_paste_image(&mut self, pane: PaneId, session: u64, local: PathBuf) {
        let name = local.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let id = self.new_transfer(pane, name, true, false, Some(local.clone()));
        self.transfers.get_mut(id).unwrap().paste_session = Some(session);
        self.request(pane, FileRequest::PasteImage { id, local });
    }

    fn start_upload(&mut self, local: PathBuf, batch: Option<u64>) {
        let Some(page) = self.files.as_ref().filter(|page| !page.path.is_empty()) else { return };
        let (pane, dir) = (page.pane, page.path.clone());
        let name = local.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| local.display().to_string());
        let id = self.new_transfer(pane, name, true, false, Some(local.clone()));
        let request = FileRequest::Upload { id, local, dir, choice: Collision::Ask };
        let transfer = self.transfers.get_mut(id).unwrap();
        transfer.batch = batch;
        transfer.retry = Some(request.clone());
        self.request(pane, request);
    }

    pub(crate) fn copy_remote_paths(&mut self) {
        if let Some(paths) = self.files.as_ref().filter(|p| p.prompt.is_none()).map(FilesPage::selected_paths).filter(|paths| !paths.is_empty()) {
            self.push(Effect::SetClipboard(self.redact_output(paths.join("\n"))));
        }
    }

    pub(crate) fn files_context_menu(&mut self, x: f32, y: f32) {
        if self.files_geometry().is_some_and(|geo| !geo.path.contains(x, y)) { self.leave_address(); }
        let Some(row) = self.presented_files().filter(|g| g.list.contains(x, y)).and_then(|g| g.rows.into_iter().find(|(_, r)| r.contains(x, y))).map(|(row, _)| row) else { return };
        let Some(page) = self.files.as_mut().filter(|p| p.prompt.is_none() && p.entry(row).is_some()) else { return };
        if !page.selected_row(row) { page.select_row(row, Mods::NONE); }
        self.open_file_path_menu(x, y);
    }

    fn start_preview(&mut self, pane: PaneId) {
        if self.viewer_reads.contains(&pane) { return; }
        let Some((id, remote)) = self.files.as_ref().filter(|page| page.pane == pane).and_then(|page| page.preview.as_ref()) else { return };
        let std::collections::btree_map::Entry::Vacant(slot) = self.viewer_requests.previews.entry(pane) else { return };
        slot.insert((*id, remote.clone()));
        self.request(pane, FileRequest::View { remote: remote.clone(), preview: true, target: Some(pane) });
    }

    pub(crate) fn request_remote_view(&mut self, pane: PaneId, remote: String) {
        self.request(pane, FileRequest::View { remote, preview: false, target: None });
    }

    pub(crate) fn view_selected_file(&mut self) {
        let Some(page) = &self.files else { return };
        let Some(entry) = page.entry(page.selected).filter(|e| !e.dir) else { return };
        self.request_remote_view(page.pane, join(&page.path, &entry.name));
    }

    pub(crate) fn view_selected_in_split(&mut self) {
        let Some(page) = &self.files else { return };
        let Some(entry) = page.entry(page.selected).filter(|e| !e.dir) else { return };
        let (pane, remote, name) = (page.pane, join(&page.path, &entry.name), entry.name.clone());
        self.close_files();
        let target = self.open_view(name, "", Some(pane));
        self.request_viewer_document(pane, target, remote);
    }

    fn download_selected(&mut self) {
        let Some(page) = self.files.as_ref() else { return };
        let (pane, paths) = (page.pane, page.selected_paths());
        let batch = (paths.len() > 1).then(|| self.next_id());
        for path in paths { self.start_download(pane, path, batch); }
    }

    fn download(&mut self, name: &str) {
        let Some(page) = self.files.as_ref() else { return };
        self.download_from(page.pane, join(&page.path, name));
    }

    fn download_from(&mut self, pane: PaneId, remote: String) {
        self.start_download(pane, remote, None);
    }

    fn start_download(&mut self, pane: PaneId, remote: String, batch: Option<u64>) {
        let name = remote.rsplit('/').next().unwrap_or(&remote).to_owned();
        let id = self.new_transfer(pane, name, false, false, None);
        let transfer = self.transfers.get_mut(id).unwrap();
        transfer.batch = batch;
        let request = FileRequest::Download { id, remote, choice: Collision::Ask };
        transfer.retry = Some(request.clone());
        self.request(pane, request);
    }

    pub(crate) fn show_transfer_conflict(&mut self) {
        use crate::i18n::{t, tf};
        use crate::overlay::{Overlay, OverlayKind, Pick};
        if !self.transfers.iter().any(|t| t.active() && t.conflict.is_some()) || !self.claim_prompt() { return; }
        while let Some(transfer) = self.transfers.iter().find(|t| t.active() && t.conflict.is_some()) {
            let (id, choice) = (transfer.id, transfer.choice);
            let (path, replaceable) = transfer.conflict.as_ref().unwrap();
            if choice != Collision::Ask && (choice != Collision::Overwrite || *replaceable) {
                self.resolve_transfer_conflict(id, choice);
                continue;
            }
            let pick = |label: &str, value: &str| Pick { label: label.to_owned(), value: value.to_owned(), ..Pick::default() };
            let mut rows = vec![pick(t("Keep both"), "keep"), pick(t("Skip"), "skip")];
            if *replaceable { rows.push(pick(t("Overwrite"), "overwrite")); }
            if transfer.batch.is_some() { rows.push(Pick { badge: "☐".into(), ..pick(t("Apply to all"), "all") }); }
            let mut overlay = Overlay::new(OverlayKind::TransferCollision(id), rows).opened(self.clock());
            overlay.question = Some(if transfer.upload {
                tf("Upload target exists: {path}", &[("path", path)])
            } else {
                tf("Download target exists: {path}", &[("path", path)])
            });
            self.overlay = Some(overlay);
            self.guard_prompt(crate::pointer::Owner::Overlay);
            self.dirty = true;
            return;
        }
    }

    pub(crate) fn choose_transfer_conflict(&mut self, id: u64, value: &str) {
        if !self.overlay.as_ref().is_some_and(|o| o.kind == crate::overlay::OverlayKind::TransferCollision(id))
            || !self.transfers.get(id).is_some_and(|row| row.active() && row.conflict.is_some()) { return; }
        if value == "all" {
            if let Some(row) = self.overlay.as_mut().and_then(|o| o.items.iter_mut().find(|p| p.value == "all")) {
                row.badge = if row.badge == "☐" { "☑" } else { "☐" }.into();
            }
            self.dirty = true;
            return;
        }
        let choice = match value { "overwrite" => Collision::Overwrite, "keep" => Collision::KeepBoth, "skip" | "cancel" => Collision::Skip, _ => return };
        let apply = value != "cancel" && self.overlay.take().is_some_and(|o| o.items.iter().any(|p| p.value == "all" && p.badge == "☑"));
        self.overlay = None;
        if let Some(batch) = self.transfers.get(id).and_then(|t| t.batch).filter(|_| apply) {
            for transfer in self.transfers.iter_mut().filter(|t| t.batch == Some(batch)) { transfer.choice = choice; }
        }
        self.resolve_transfer_conflict(id, choice);
        self.show_transfer_conflict();
        self.dirty = true;
    }

    fn resolve_transfer_conflict(&mut self, id: u64, choice: Collision) {
        let Some(t) = self.transfers.get_mut(id).filter(|t| t.active()) else { return };
        if t.conflict.take().is_none() { return; }
        if choice == Collision::Skip {
            t.state = TransferState::Done(crate::i18n::t("Skipped").into());
            self.finish_transfer(id);
        } else if let Some(mut request) = t.retry.clone() {
            match &mut request {
                FileRequest::Download { choice: retry, .. } | FileRequest::Upload { choice: retry, .. } => *retry = choice,
                _ => return,
            }
            let pane = t.pane;
            self.request(pane, request);
        }
    }

    fn edit_locally(&mut self, name: &str) {
        let Some(page) = self.files.as_ref() else { return };
        let (pane, remote) = (page.pane, join(&page.path, name));
        let id = self.new_transfer(pane, name.to_owned(), false, true, None);
        self.request(pane, FileRequest::Edit { id, remote });
    }

    fn new_transfer(&mut self, pane: PaneId, name: String, upload: bool, edit: bool, local: Option<PathBuf>) -> u64 {
        if let Some(page) = self.files.as_mut().filter(|page| page.pane == pane && page.history_closed) {
            page.history_closed = false;
            page.history_collapsed = false;
        }
        let id = self.next_id();
        let host = self.panes.get(&pane).and_then(|p| p.profile.ssh.clone()).unwrap_or_default();
        self.transfers.push(Transfer { id, pane, name, upload, edit, done: 0, total: 0, state: TransferState::Running, local, host, paste_session: None, bytes_per_second: 0, sample_at: self.clock(), sample_bytes: 0, cancel_pending: false, batch: None, retry: None, conflict: None, choice: Collision::Ask });
        self.dirty = true;
        id
    }

    fn activate_row(&mut self, row: usize) {
        let Some(page) = self.files.as_ref() else { return };
        if page.is_up(row) {
            let up = parent(&page.path);
            return self.browse(up);
        }
        let Some(entry) = page.entry(row).cloned() else { return };
        if entry.link {
            let path = join(&page.path, &entry.name);
            self.request_navigation(|id| FileRequest::OpenLink { id, path });
        } else if entry.dir {
            let path = join(&page.path, &entry.name);
            self.browse(path);
        } else {
            self.download(&entry.name);
        }
    }

    fn refresh_files(&mut self, pane: PaneId, dir: String) {
        let Some(page) = self.files.as_mut().filter(|page| page.pane == pane) else { return };
        if page.pending.is_some() {
            page.deferred_refresh.insert(dir);
        } else if page.path == dir {
            self.browse(dir);
        }
    }

    pub fn edit_refused(&mut self) {
        self.toast(crate::i18n::t("This file type can run programs, so it was not opened. Download the file or set a file editor in the settings.").to_owned(), std::time::Duration::from_secs(6));
    }

    pub fn files_reply(&mut self, pane: PaneId, reply: FileReply) {
        self.dirty = true;
        let visible = self.files.as_ref().is_some_and(|p| p.pane == pane);
        let finishing = match &reply {
            FileReply::Downloaded { id, .. } | FileReply::Uploaded { id, .. } | FileReply::Failed { id: Some(id), .. } | FileReply::Collision { id, .. } => Some(*id),
            _ => None,
        };
        match reply {
            FileReply::Listing { id, path, entries } => {
                let Some(page) = self.files.as_mut().filter(|p| visible && p.pending == Some(id)) else { return };
                page.pending = None;
                self.last_dirs.insert(pane, path.clone());
                let keep = (page.path == path).then(|| page.entry(page.selected).map(|e| e.name.clone())).flatten();
                if page.path != path { page.prompt = None; }
                page.path = path;
                page.crumb_widths.clear();
                page.names = Vec::new();
                page.deferred_keys = true;
                page.shown = Vec::with_capacity(entries.len());
                page.entries = entries;
                page.sort_entries();
                page.loading = false;
                page.error = None;
                page.query.clear();
                page.refilter();
                self.list_motion.files = Default::default();
                if let Some(name) = keep {
                    if let Some(row) = (0..page.rows()).find(|&r| page.entry(r).is_some_and(|e| e.name == name)) {
                        page.selected = row;
                    }
                }
                let refresh = page.take_deferred_refresh();
                self.reveal_file();
                if let Some(dir) = refresh { self.browse(dir); }
            }
            FileReply::Viewed { remote, target: Some(target), result } if target != pane => {
                self.viewer_reply(pane, target, &remote, result);
            }
            FileReply::Viewed { remote, target: Some(_), result } if self.viewer_reads.contains(&pane) => {
                if !matches!(self.saved_files.get(&pane), Some(crate::file_viewer::SavedFile::Remote { path, .. }) if path == &remote) { return; }
                self.viewer_reads.remove(&pane);
                self.file_view_loaded(crate::file_viewer::Source::Remote { pane, path: remote }, result, None, Some(pane));
                self.start_preview(pane);
            }
            FileReply::Viewed { remote, target: Some(_), result } => {
                let Some((id, path)) = self.viewer_requests.previews.get(&pane) else { return };
                if path != &remote { return; }
                let current = self.files.as_mut().filter(|page| visible && page.preview.as_ref().is_some_and(|(active, _)| active == id));
                self.viewer_requests.previews.remove(&pane);
                let Some(page) = current else { return self.start_preview(pane) };
                page.preview = None;
                if result.is_ok() { self.close_files(); }
                self.file_view_loaded(crate::file_viewer::Source::Remote { pane, path: remote }, result, None, None);
            }
            FileReply::Viewed { remote, target, result } => {
                if visible && target.is_none() && result.is_ok() { self.close_files(); }
                self.file_view_loaded(crate::file_viewer::Source::Remote { pane, path: remote }, result, None, target);
            }
            FileReply::LinkFile { id, path } => {
                let Some(page) = self.files.as_mut().filter(|p| visible && p.pending == Some(id)) else { return };
                page.pending = None;
                page.loading = false;
                let refresh = page.take_deferred_refresh();
                self.download_from(pane, path);
                if let Some(dir) = refresh { self.browse(dir); }
            }
            FileReply::NavigationFailed { id, error } => {
                let Some(page) = self.files.as_mut().filter(|p| visible && p.pending == Some(id)) else { return };
                page.pending = None;
                page.loading = false;
                if let Some(dir) = page.take_deferred_refresh() { self.browse(dir); }
                if let Some(page) = self.files.as_mut() { page.error = Some(error); }
            }
            FileReply::Changed { dir } => {
                self.refresh_files(pane, dir);
            }
            FileReply::Progress { id, done, total } => {
                let now = self.clock();
                if let Some(t) = self.transfers.get_mut(id).filter(|t| t.pane == pane && t.active()) {
                    t.progress(done, total, now);
                }
            }
            FileReply::Collision { id, path, replaceable } => {
                if let Some(t) = self.transfers.get_mut(id).filter(|t| t.pane == pane && t.active()) {
                    if t.cancel_pending {
                        t.state = TransferState::Done(crate::i18n::t("Skipped").into());
                    } else { t.conflict = Some((path, replaceable)); }
                }
                self.show_transfer_conflict();
            }
            FileReply::Downloaded { id, local } => {
                if let Some(t) = self.transfers.get_mut(id) {
                    t.done = t.total.max(t.done);
                    t.state = TransferState::Done(crate::i18n::tf("saved to {path}", &[("path", &local.display().to_string())]));
                    t.local = Some(local);
                }
            }
            FileReply::Uploaded { id, remote } => {
                if let Some(session) = self.transfers.get_mut(id).filter(|t| t.pane == pane && !t.cancel_pending).and_then(|t| t.paste_session.take()) {
                    self.insert_image_path(pane, session, &remote);
                }
                if let Some(t) = self.transfers.get_mut(id) {
                    t.done = t.total.max(t.done);
                    t.state = TransferState::Done(crate::i18n::tf("uploaded to {path}", &[("path", &remote)]));
                }
                self.refresh_files(pane, parent(&remote));
            }
            FileReply::Editing { id, local } => {
                if let Some(t) = self.transfers.get_mut(id).filter(|t| {
                    t.pane == pane && t.edit && !t.cancel_pending && matches!(t.state, TransferState::Running)
                }) {
                    t.done = t.total.max(t.done);
                    t.state = TransferState::Editing { saves: 0 };
                    t.local = Some(local.clone());
                    self.push(Effect::Open(local.display().to_string()));
                }
            }
            FileReply::Saved { id, remote } => {
                if let Some(t) = self.transfers.get_mut(id) {
                    if let TransferState::Editing { saves } = &mut t.state {
                        *saves += 1;
                        self.toast(crate::i18n::tf("Saved {path}", &[("path", &remote)]), crate::app::TOAST);
                    }
                }
                self.refresh_files(pane, parent(&remote));
            }
            FileReply::SaveFailed { id, error } => {
                if self.transfers.get(id).is_some_and(|t| t.pane == pane && matches!(t.state, TransferState::Editing { .. })) {
                    self.toast(error, crate::app::TOAST);
                }
            }
            FileReply::Failed { id: Some(id), error } => {
                if self.transfers.get_mut(id).filter(|t| t.pane == pane && !t.cancel_pending).and_then(|t| t.paste_session.take()).is_some() {
                    self.image_paste_failed(&error);
                }
                if let Some(t) = self.transfers.get_mut(id) {
                    t.state = match (&t.state, error.as_str()) {
                        (TransferState::Editing { saves }, "cancelled") => TransferState::Done(crate::i18n::tf("editing stopped after {saves} saves", &[("saves", &saves.to_string())])),
                        _ => TransferState::Failed(error),
                    };
                }
            }
            FileReply::Failed { id: None, error } => {
                if let Some(page) = self.files.as_mut().filter(|_| visible) {
                    page.loading = page.pending.is_some();
                    page.error = Some(error);
                }
            }
        }
        if let Some(id) = finishing { self.finish_transfer(id); }
    }

    fn reveal_file(&mut self) {
        let Some(geo) = self.files_geometry() else { return };
        let rh = (ROW_H * self.ui()).round();
        let Some(page) = self.files.as_mut() else { return };
        page.scroll = geo.scroll;
        let top = page.selected as f32 * rh;
        if top < page.scroll {
            page.scroll = top;
        } else if top + rh > page.scroll + geo.list.h {
            page.scroll = top + rh - geo.list.h;
        }
        page.scroll = page.scroll.clamp(0.0, (geo.height - geo.list.h).max(0.0));
    }

    fn commit_prompt(&mut self) {
        let Some(page) = self.files.as_mut() else { return };
        let Some(prompt) = page.prompt.take() else { return };
        let (pane, dir) = (page.pane, page.path.clone());
        match prompt {
            Prompt::NewFolder(name) if !name.trim().is_empty() => self.request(pane, FileRequest::Mkdir(join(&dir, name.trim()))),
            Prompt::Rename { from, text } if !text.trim().is_empty() && text.trim() != from => self.request(pane, FileRequest::Rename { from: join(&dir, &from), to: join(&dir, text.trim()) }),
            Prompt::Delete { name, dir: is_dir } => self.request(pane, FileRequest::Remove { path: join(&dir, &name), dir: is_dir }),
            Prompt::GoTo(path) if !path.trim().is_empty() => self.browse(path.trim().to_owned()),
            Prompt::Upload(path) if !path.trim().is_empty() => self.upload(PathBuf::from(path.trim().trim_matches('"'))),
            Prompt::Chmod { name, dir: is_dir, text } => {
                if let Ok(mode) = u32::from_str_radix(text.trim(), 8) {
                    if mode <= 0o7777 {
                        self.request(pane, FileRequest::Chmod { path: join(&dir, &name), mode, recursive: is_dir });
                    }
                }
            }
            _ => {}
        }
        self.dirty = true;
    }

    fn selected_entry(&self) -> Option<FileEntry> {
        let page = self.files.as_ref()?;
        page.entry(page.selected).cloned()
    }

    pub(crate) fn files_key(&mut self, key: Key, mods: Mods) {
        let Some(page) = self.files.as_mut() else { return };
        self.dirty = true;
        if let Some(prompt) = page.prompt.as_mut() {
            let text = match prompt {
                Prompt::NewFolder(t) | Prompt::GoTo(t) | Prompt::Upload(t) | Prompt::Rename { text: t, .. } | Prompt::Chmod { text: t, .. } => Some(t),
                Prompt::Delete { .. } => None,
            };
            match key {
                Key::Escape => page.prompt = None,
                Key::Enter => self.commit_prompt(),
                Key::Backspace => {
                    if let Some(t) = text {
                        if mods.ctrl {
                            t.clear();
                        } else {
                            t.pop();
                        }
                    }
                }
                Key::Char('V') if mods.ctrl => self.request_paste(),
                _ => {}
            }
            return;
        }
        let previous_scroll = page.scroll;
        if key == Key::Tab {
            page.crumb = match (page.crumb, breadcrumbs(&page.path).len()) {
                (None, count) if count > 0 => Some(count - 1),
                _ => None,
            };
            return;
        }
        if let Some(index) = page.crumb {
            let crumbs = breadcrumbs(&page.path);
            match key {
                Key::Escape | Key::Down => { page.crumb = None; return; }
                Key::Left => { page.crumb = Some(index.saturating_sub(1)); return; }
                Key::Right => { page.crumb = Some((index + 1).min(crumbs.len().saturating_sub(1))); return; }
                Key::Enter => {
                    if let Some(crumb) = crumbs.get(index) { self.browse(crumb.path.clone()); }
                    return;
                }
                _ => {}
            }
        }
        match key {
            Key::Escape if !page.query.is_empty() => {
                page.query.clear();
                page.refilter();
                self.list_motion.files = Default::default();
            }
            Key::Escape => return self.close_files(),
            Key::Up => page.step(-1, mods),
            Key::Down => page.step(1, mods),
            Key::PageUp => page.step(-10, mods),
            Key::PageDown => page.step(10, mods),
            Key::Home => page.step(isize::MIN / 2, mods),
            Key::End => page.step(isize::MAX / 2, mods),
            Key::Enter => {
                let row = page.selected;
                self.activate_row(row);
            }
            Key::Backspace if !page.query.is_empty() => {
                page.query.pop();
                page.refilter();
                self.list_motion.files = Default::default();
            }
            Key::Backspace => {
                let up = parent(&page.path);
                self.browse(up);
            }
            Key::F(5) => {
                let path = page.path.clone();
                self.browse(path);
            }
            Key::Space if mods == Mods::NONE => {
                self.swallow_char = true;
                if let Some(entry) = page.entry(page.selected).filter(|e| !e.dir) {
                    let (pane, remote) = (page.pane, join(&page.path, &entry.name));
                    if !page.loading && page.preview.as_ref().is_none_or(|(_, path)| *path != remote) {
                        let id = self.next_id();
                        self.files.as_mut().unwrap().preview = Some((id, remote));
                        self.start_preview(pane);
                    }
                }
            }
            Key::F(7) => page.prompt = Some(Prompt::NewFolder(String::new())),
            Key::F(4) => {
                if let Some(e) = self.selected_entry().filter(|e| !e.dir) {
                    self.edit_locally(&e.name);
                }
            }
            Key::Char('C') if mods.ctrl => self.copy_remote_paths(),
            Key::Char('D') if mods.ctrl => self.download_selected(),
            Key::F(9) => {
                if let Some(e) = self.selected_entry() {
                    let text = e.mode.map(|m| format!("{:o}", m & 0o7777)).unwrap_or_default();
                    if let Some(page) = self.files.as_mut() {
                        page.prompt = Some(Prompt::Chmod { name: e.name, dir: e.dir, text });
                    }
                }
            }
            Key::F(3) => {
                let columns: Vec<_> = self.files_geometry().map(|geo| geo.columns.into_iter().map(|(column, _)| column).collect()).unwrap_or_default();
                if let Some(page) = self.files.as_mut() {
                    let at = columns.iter().position(|column| *column == page.sort).map_or(0, |at| at + 1);
                    let next = columns.get(at).or(columns.first()).copied().filter(|_| !mods.shift).unwrap_or(page.sort);
                    page.sort_by(next);
                }
                self.list_motion.files = Default::default();
            }
            Key::Char('E') if mods.ctrl => {
                if let Some(e) = self.selected_entry().filter(|e| !e.dir) {
                    self.edit_locally(&e.name);
                }
            }
            Key::F(2) => {
                if let Some(e) = self.selected_entry() {
                    if let Some(page) = self.files.as_mut() {
                        page.prompt = Some(Prompt::Rename { from: e.name.clone(), text: e.name });
                    }
                }
            }
            Key::Delete => {
                if let Some(e) = self.selected_entry() {
                    if let Some(page) = self.files.as_mut() {
                        page.prompt = Some(Prompt::Delete { name: e.name, dir: e.dir });
                    }
                }
            }
            Key::Char('L') if mods.ctrl && mods.shift => self.browse_shell(),
            Key::Char('L') if mods.ctrl => {
                page.crumb = None;
                page.prompt = Some(Prompt::GoTo(page.path.clone()));
            }
            Key::Char('U') if mods.ctrl => page.prompt = Some(Prompt::Upload(String::new())),
            Key::Char('V') if mods.ctrl => self.request_paste(),
            _ => {}
        }
        self.reveal_file();
        if crate::list_motion::scroll_key(key) {
            let (animate, now) = (self.animations(), self.clock());
            if let Some(page) = self.files.as_ref() {
                self.list_motion.files.retarget(previous_scroll, page.scroll, animate, now);
            }
        }
    }

    pub(crate) fn files_text(&mut self, text: &str) {
        let Some(page) = self.files.as_mut() else { return };
        let clean: String = text.chars().filter(|c| !c.is_control()).collect();
        if clean.is_empty() {
            return;
        }
        match page.prompt.as_mut() {
            Some(Prompt::NewFolder(t) | Prompt::GoTo(t) | Prompt::Upload(t) | Prompt::Rename { text: t, .. } | Prompt::Chmod { text: t, .. }) => t.push_str(&clean),
            Some(Prompt::Delete { .. }) => {}
            None => {
                page.crumb = None;
                page.query.push_str(&clean);
                page.refilter();
                self.list_motion.files = Default::default();
            }
        }
        self.dirty = true;
    }

    fn leave_address(&mut self) {
        if let Some(page) = &mut self.files {
            page.crumb = None;
            if matches!(page.prompt, Some(Prompt::GoTo(_))) {
                page.prompt = None;
                self.primary.reset_field();
                self.dirty = true;
            }
        }
    }

    pub(crate) fn files_click(&mut self, x: f32, y: f32, clicks: u8) {
        let Some(geo) = self.presented_files() else { return };
        self.dirty = true;
        if !geo.path.contains(x, y) { self.leave_address(); }
        if let Some((column, _)) = geo.columns.iter().find(|(_, r)| r.contains(x, y)) {
            if let Some(page) = &mut self.files { page.sort_by(*column); }
            self.list_motion.files = Default::default();
            return self.reveal_file();
        }
        if let (Some([header, clear, close]), Some(page)) = (geo.history, &mut self.files) {
            if header.contains(x, y) { page.history_collapsed = !page.history_collapsed; return; }
            if close.contains(x, y) { page.history_closed = true; return; }
            if clear.contains(x, y) {
                self.transfers.clear_history(page.pane);
                return;
            }
        }
        if geo.close.contains(x, y) {
            return self.close_files();
        }
        if geo.transfer_button.contains(x, y) {
            return self.toggle_global_transfers();
        }
        if geo.shell_directory.is_some_and(|r| r.contains(x, y)) {
            return self.browse_shell();
        }
        if let Some((_, crumb, _)) = geo.crumbs.iter().find(|(_, _, r)| r.contains(x, y)) {
            return self.browse(crumb.path.clone());
        }
        if geo.path.contains(x, y) {
            if let Some(page) = self.files.as_mut().filter(|p| p.prompt.is_none()) {
                page.crumb = None;
                page.prompt = Some(Prompt::GoTo(page.path.clone()));
            }
            return;
        }
        if let Some((id, _)) = geo.transfers.iter().find(|(_, r)| r.contains(x, y)) {
            return self.transfer_action(*id);
        }
        if !geo.list.contains(x, y) {
            return;
        }
        let Some((row, _)) = geo.rows.iter().find(|(_, r)| r.contains(x, y)).copied() else { return };
        if let Some(page) = self.files.as_mut() {
            page.prompt = None;
            page.crumb = None;
            page.select_row(row, self.mouse_mods);
        }
        if clicks >= 2 {
            self.activate_row(row);
        }
    }

    pub(crate) fn files_wheel(&mut self, dy: f32, pixels: Option<f32>) {
        let Some(geo) = self.files_geometry() else { return };
        let rh = (ROW_H * self.ui()).round();
        let (animate, now) = (self.animations(), self.clock());
        let Some(page) = self.files.as_mut() else { return };
        page.scroll = self.list_motion.files.wheel(geo.scroll, (geo.height - geo.list.h).max(0.0), dy * 3.0 * rh, pixels, animate, now);
        self.dirty = true;
    }

    pub(crate) fn files_dropped(&mut self, paths: Vec<String>) {
        if self.files.as_ref().map(|page| page.pane).is_some_and(|id| self.input_blocked(id)) { return; }
        let batch = (paths.len() > 1).then(|| self.next_id());
        for p in paths {
            self.start_upload(PathBuf::from(p), batch);
        }
    }
}

#[cfg(test)]
#[path = "../test/files.rs"]
mod tests;
