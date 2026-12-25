use crate::app::{App, Effect};
use crate::panes::PaneId;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitInfo {
    pub branch: String,
    pub dirty: bool,
}

impl GitInfo {
    pub fn label(&self) -> String {
        format!("\u{2387} {}{}", self.branch, if self.dirty { "*" } else { "" })
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct PaneGit {
    dir: String,
    seq: u64,
    request: u64,
    pub(crate) info: Option<GitInfo>,
}

pub fn parse_branch(head: &str) -> Option<String> {
    let head = head.trim();
    (!head.is_empty() && !head.contains(char::is_whitespace)).then(|| head.to_owned())
}

pub(crate) fn is_network_path(path: &str) -> bool {
    let separator = ['/', '\\'];
    let Some(share) = path.strip_prefix(separator).and_then(|path| path.strip_prefix(separator)) else { return false };
    let server = share.split(separator).next().unwrap_or_default();
    cfg!(windows) && !["wsl.localhost", "wsl$"].iter().any(|local| server.eq_ignore_ascii_case(local))
}

impl App {
    pub(crate) fn wants_git(&self, pane: PaneId) -> bool {
        self.panes.get(&pane).is_some_and(|p| {
            p.profile.is_local() && !p.profile.is_wsl() && !p.profile.viewer && p.exited.is_none()
                && (self.config.appearance.pane_titles || p.name.is_some())
        })
    }

    pub(crate) fn poll_git_status(&mut self) {
        if self.git_status.is_empty() && !self.panes.keys().any(|&pane| self.wants_git(pane)) { return; }
        let panes: Vec<PaneId> = self.panes.keys().copied().collect();
        for pane in panes {
            if !self.wants_git(pane) || self.folder_is_elsewhere(pane) {
                self.git_status.remove(&pane);
                continue;
            }
            self.observe_folder(pane);
            let Some(dir) = self.pane_cwd(pane).filter(|dir| !dir.is_empty()) else { continue };
            if is_network_path(&dir) {
                self.git_status.remove(&pane);
                continue;
            }
            let seq = self.panes.get(&pane).map_or(0, |p| p.command_seq);
            let entry = self.git_status.entry(pane).or_default();
            if entry.dir != dir || entry.seq != seq {
                if entry.dir != dir {
                    entry.info = None;
                }
                entry.dir.clone_from(&dir);
                entry.seq = seq;
                static NEXT: AtomicU64 = AtomicU64::new(1);
                entry.request = NEXT.fetch_add(1, Ordering::Relaxed);
                self.effects.push(Effect::GitStatus { pane, dir, request: entry.request });
            }
        }
    }

    pub fn set_git_status(&mut self, pane: PaneId, request: u64, info: Option<GitInfo>) {
        if let Some(entry) = self.git_status.get_mut(&pane).filter(|entry| entry.request == request) {
            if entry.info != info {
                entry.info = info;
                self.dirty = true;
            }
        }
    }

    pub(crate) fn pane_git(&self, pane: PaneId) -> Option<&GitInfo> {
        self.git_status.get(&pane).and_then(|entry| entry.info.as_ref())
    }
}

#[cfg(test)]
#[path = "../test/git_status.rs"]
mod tests;
