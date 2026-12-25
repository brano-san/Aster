use crate::app::{App, Effect};
use crate::i18n::{t, tf};
use crate::input::{Key, Mods};
use crate::panes::PaneId;
use aster_gfx::render::Rect;
use std::path::PathBuf;

#[derive(Debug)]
pub enum DiffError {
    Stderr,
    Limit,
    Path,
    Status,
    Original,
    Cwd,
    Reader,
    Exit(Option<i32>, String),
    Io(std::io::Error),
}

impl From<std::io::Error> for DiffError {
    fn from(error: std::io::Error) -> Self { Self::Io(error) }
}

impl DiffError {
    pub fn message(&self) -> String {
        match self {
            Self::Stderr => t("Could not read Git diagnostics").into(),
            Self::Limit => t("Git output exceeds 8 MiB").into(),
            Self::Path => t("Invalid repository path").into(),
            Self::Status => t("Invalid Git status data").into(),
            Self::Original => t("Missing original path").into(),
            Self::Cwd => t("Working directory unavailable").into(),
            Self::Reader => t("Could not read the file list").into(),
            Self::Exit(code, detail) => {
                let reason = code.map_or_else(|| t("process terminated").to_owned(), |n| tf("exit code {code}", &[("code",&n.to_string())]));
                let reason = if detail.is_empty() { reason } else { format!("{reason}: {detail}") };
                tf("Git command failed: {reason}", &[("reason",&reason)])
            }
            Self::Io(error) => error.to_string(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Target { pub cwd: Option<PathBuf>, pub pid: Option<u32>, pub fallback: Option<PathBuf> }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change { pub status: [u8; 2], pub path: PathBuf, pub old: Option<PathBuf> }

pub enum Job { List(Target), Patch(PathBuf, Change) }
pub enum ResultData { NoRepository, Files(PathBuf, Vec<Change>), Patch(Vec<String>) }

pub(crate) struct Viewer {
    target: Target,
    persist: bool,
    version: u64,
    running: Option<u64>,
    next: Option<Job>,
    pub files: Vec<Change>,
    pub selected: usize,
    pub list_top: usize,
    pub lines: Vec<String>,
    pub top: usize,
    pub left: usize,
    pub notice: String,
}

pub(crate) fn columns(area: Rect) -> (Rect, Rect) {
    let w = (area.w * 0.33).round();
    (Rect::new(area.x, area.y, w, area.h), Rect::new(area.x + w, area.y, area.w - w, area.h))
}

impl App {
    pub(crate) fn open_git_diff(&mut self) {
        let Some(p) = self.focused_pane().and_then(|id| self.panes.get(&id)).filter(|p| p.profile.is_local() && !p.profile.viewer && !p.profile.is_wsl()) else { return };
        let target = Target { cwd: p.terminal.lock().cwd().map(PathBuf::from), pid: p.cwd_probe_pid(),
            fallback: p.pending.as_ref().and_then(|l| l.cwd.as_ref()).or(p.profile.cwd.as_ref()).map(PathBuf::from) };
        let persist = !p.profile.private;
        let id = self.open_view(t("Show Git changes").into(), "", None);
        self.init_git_view(id, target, persist);
    }

    pub(crate) fn init_git_view(&mut self, pane: PaneId, target: Target, persist: bool) {
        self.git_views.insert(pane, Viewer { target: target.clone(), persist, version: 0, running: None, next: None, files: vec![], selected: 0, list_top: 0,
            lines: vec![], top: 0, left: 0, notice: String::new() });
        self.request_git_view(pane, Job::List(target));
    }

    fn request_git_view(&mut self, pane: PaneId, job: Job) {
        let view = self.git_views.get_mut(&pane).unwrap();
        view.version = crate::search_sessions::next_id();
        view.notice = t("Reading Git changes…").into();
        if view.running.is_some() { view.next = Some(job); }
        else {
            view.running = Some(view.version);
            self.effects.push(Effect::ReadGit { pane, version: view.version, job });
        }
        self.dirty = true;
    }

    pub fn git_view_ready(&mut self, pane: PaneId, version: u64, result: Result<ResultData, String>) {
        let Some(v) = self.git_views.get_mut(&pane).filter(|v| v.running == Some(version)) else { return };
        v.running = None;
        if let Some(job) = v.next.take() {
            v.running = Some(v.version);
            self.effects.push(Effect::ReadGit { pane, version: v.version, job });
            return;
        }
        self.dirty = true;
        match result {
            Ok(ResultData::Files(root, files)) => {
                if v.persist { self.saved_files.insert(pane, crate::file_viewer::SavedFile::Git { root: root.clone() }); }
                let selected = v.files.get(v.selected).and_then(|old| files.iter().position(|f| f.path == old.path)).unwrap_or(0);
                v.files = files;
                v.target.cwd = Some(root);
                v.selected = selected;
                v.list_top = v.list_top.min(selected);
                v.lines.clear();
                if v.files.is_empty() { v.notice = t("Working tree is clean").into(); }
                else { self.select_git_file(pane, selected); }
            }
            Ok(ResultData::Patch(lines)) => {
                v.lines = lines;
                v.notice = if v.lines.is_empty() { t("No textual changes").into() } else { String::new() };
            }
            Ok(ResultData::NoRepository) => {
                v.files.clear();
                v.lines.clear();
                v.notice = t("This folder is not in a Git repository").into();
            }
            Err(error) => { v.lines.clear(); v.notice = tf("Could not read Git changes: {error}", &[("error", &error)]); }
        }
    }

    pub(crate) fn split_git_view(&mut self, pane: PaneId) -> bool {
        let Some(v) = self.git_views.get(&pane) else { return false };
        let (target, persist) = (v.target.clone(), v.persist);
        let id = self.open_view(t("Show Git changes").into(), "", Some(pane));
        self.init_git_view(id, target, persist);
        true
    }

    fn select_git_file(&mut self, pane: PaneId, index: usize) {
        let v = self.git_views.get_mut(&pane).unwrap();
        let Some((root, file)) = v.target.cwd.clone().zip(v.files.get(index).cloned()) else { return };
        v.selected = index;
        v.top = 0;
        v.left = 0;
        v.lines.clear();
        self.request_git_view(pane, Job::Patch(root, file));
    }

    fn git_view_area(&self, pane: PaneId) -> Option<Rect> {
        let (_, area) = self.layout.panes.iter().find(|(id, _)| *id == pane)?;
        Some(self.pane_terminal_rect(pane, *area))
    }

    pub(crate) fn git_view_key(&mut self, key: Key, mods: Mods) -> bool {
        let Some(pane) = self.focused_pane() else { return false };
        if mods.any() { return false; }
        let page = self.git_view_area(pane).zip(self.metrics).map_or(10, |(area, m)| (area.h / m.h).floor().max(1.0) as usize);
        let Some(v) = self.git_views.get_mut(&pane) else { return false };
        match key {
            Key::F(5) => { let target = v.target.clone(); self.request_git_view(pane, Job::List(target)); }
            Key::Enter => {
                if let Some(path) = v.target.cwd.as_ref().zip(v.files.get(v.selected)).map(|(root, f)| root.join(&f.path)) { self.request_file_view(path); }
                self.swallow_control = true;
            }
            Key::Up | Key::Down | Key::Home | Key::End => {
                let last = v.files.len().saturating_sub(1);
                let next = match key { Key::Up => v.selected.saturating_sub(1), Key::Home => 0, Key::End => last, _ => (v.selected + 1).min(last) };
                v.list_top = v.list_top.min(next).max((next + 1).saturating_sub(page));
                if v.selected != next { self.select_git_file(pane, next); }
            }
            Key::PageUp => v.top = v.top.saturating_sub(page),
            Key::PageDown => v.top = (v.top + page).min(v.lines.len().saturating_sub(page)),
            Key::Left => v.left = v.left.saturating_sub(4),
            Key::Right => v.left = v.left.saturating_add(4),
            _ => return false,
        }
        self.dirty = true;
        true
    }

    pub(crate) fn git_view_pointer(&mut self, pane: PaneId, x: f32, y: f32, wheel: Option<isize>) -> bool {
        let Some(area) = self.git_view_area(pane) else { return false };
        let Some(m) = self.metrics else { return false };
        let Some(v) = self.git_views.get_mut(&pane) else { return false };
        let page = (area.h / m.h).floor().max(1.0) as usize;
        let list = columns(area).0.contains(x, y);
        if let Some(delta) = wheel {
            if list { v.list_top = v.list_top.saturating_add_signed(delta).min(v.files.len().saturating_sub(page)); }
            else { v.top = v.top.saturating_add_signed(delta).min(v.lines.len().saturating_sub(page)); }
        } else {
            let index = v.list_top + ((y - area.y) / m.h).floor().max(0.0) as usize;
            self.focus_pane(pane);
            if list { self.select_git_file(pane, index); }
        }
        self.dirty = true;
        true
    }
}

#[cfg(test)]
#[path = "../test/git_diff.rs"]
mod tests;
