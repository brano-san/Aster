use crate::app::{App, CwdProbe, Tab, Wake};
use crate::i18n::t;
use crate::overlay::{OverlayKind, Pick};
use crate::panes::PaneId;
use crate::session::{NodeState, PaneState};
use std::sync::mpsc::{self, Receiver, TryRecvError};

const TAB: &str = "tab:";
const CLOSED_TAB: &str = "closed-tab:";

fn pane_at<'a>(node: &'a NodeState, index: &mut usize) -> Option<&'a PaneState> {
    match node {
        NodeState::Pane(pane) if *index == 0 => Some(pane),
        NodeState::Viewer { .. } if *index == 0 => None,
        NodeState::Viewer { .. } | NodeState::Pane(_) => {
            *index -= 1;
            None
        }
        NodeState::Split { a, b, .. } => pane_at(a, index).or_else(|| pane_at(b, index)),
    }
}

fn join_present(parts: &[&str], separator: &str) -> String {
    let mut out = String::with_capacity(parts.iter().map(|part| part.len() + separator.len()).sum());
    for part in parts.iter().filter(|part| !part.is_empty()) {
        if !out.is_empty() { out.push_str(separator); }
        out.push_str(part);
    }
    out
}

fn tab_source_label(title: &str, profile: &str, cwd: &str) -> String {
    join_present(&[title, profile, cwd], " ")
}

struct ProbedDirectory {
    key: u64,
    pane: PaneId,
    pid: u32,
    cwd: String,
}

pub(crate) struct TabPickProbe(Receiver<Vec<ProbedDirectory>>);

impl App {
    fn inactive_tabs(&self) -> impl Iterator<Item = &Tab> {
        self.tabs.iter().enumerate().filter_map(|(i, tab)| (i != self.active).then_some(tab))
    }

    pub(crate) fn tab_picks(&self) -> Vec<Pick> {
        let mut tabs: Vec<_> = self.inactive_tabs().collect();
        tabs.sort_by_cached_key(|tab| self.mru.rank(tab.key));
        tabs.into_iter().map(|tab| self.tab_pick(tab, None)).collect()
    }

    fn tab_pick(&self, tab: &Tab, probed_cwd: Option<&str>) -> Pick {
        let label = self.title_for_tab(tab);
        let (hint, source_label) = match self.panes.get(&tab.focus) {
            Some(pane) => {
                let terminal = pane.terminal.lock();
                let cwd = terminal.reported_cwd().or(probed_cwd).or_else(|| terminal.cwd()).or_else(|| {
                    pane.pending.as_ref().and_then(|launch| launch.cwd.as_deref())
                }).unwrap_or_default();
                let profile = pane.profile.name.as_str();
                (join_present(&[profile, cwd], " · "), tab_source_label(&label, profile, cwd))
            }
            None => (String::new(), tab_source_label(&label, "", "")),
        };
        Pick { label, source_label, hint, value: format!("{TAB}{}", tab.key), ..Pick::default() }
    }

    pub(crate) fn closed_tab_picks(&self) -> impl Iterator<Item = Pick> + '_ {
        self.closed_tabs.iter().rev().enumerate().map(|(index, tab)| {
            let mut focus = tab.focus;
            let pane = pane_at(&tab.root, &mut focus).or_else(|| pane_at(&tab.root, &mut 0));
            let (profile, cwd) = pane.map_or(("", ""), |pane| {
                (pane.profile.name.as_str(), pane.cwd.as_deref().or(pane.profile.cwd.as_deref()).unwrap_or_default())
            });
            let label = tab.title.as_deref().filter(|title| !title.is_empty()).unwrap_or(profile).to_owned();
            let source_label = tab_source_label(&label, profile, cwd);
            let hint = join_present(&[t("Reopen closed tab"), cwd], " · ");
            Pick { label, source_label, hint, value: format!("{CLOSED_TAB}{index}"), ..Pick::default() }
        })
    }

    pub(crate) fn choose_tab_pick(&mut self, value: &str) -> bool {
        if let Some(index) = value.strip_prefix(CLOSED_TAB) {
            if let Ok(index) = index.parse() {
                self.reopen_closed_tab(index);
            }
            return true;
        }
        let Some(key) = value.strip_prefix(TAB) else { return false };
        if let Ok(key) = key.parse::<u64>() {
            if let Some(index) = self.tabs.iter().position(|tab| tab.key == key) {
                self.activate(index);
            }
        }
        true
    }

    pub(crate) fn start_tab_pick_probe(&mut self, probe: Option<CwdProbe>, wake: Wake) {
        self.tab_pick_probe = None;
        let Some(probe) = probe else { return };
        let targets: Vec<_> = self.inactive_tabs().filter_map(|tab| {
            let pane = self.panes.get(&tab.focus)?;
            if pane.exited.is_some() || pane.terminal.lock().reported_cwd().is_some() {
                return None;
            }
            Some((tab.key, tab.focus, pane.cwd_probe_pid()?))
        }).collect();
        if targets.is_empty() {
            return;
        }
        let (send, recv) = mpsc::channel();
        let worker = std::thread::Builder::new().name("aster-tab-cwd".into()).spawn(move || {
            let directories = targets.into_iter().filter_map(|(key, pane, pid)| {
                let cwd = probe(pid)?;
                Some(ProbedDirectory { key, pane, pid, cwd })
            }).collect();
            if send.send(directories).is_ok() {
                wake();
            }
        });
        if worker.is_ok() {
            self.tab_pick_probe = Some(TabPickProbe(recv));
        }
    }

    pub(crate) fn poll_tab_pick_probe(&mut self) {
        if !self.overlay.as_ref().is_some_and(|o| matches!(o.kind, OverlayKind::Commands | OverlayKind::Tabs)) {
            self.tab_pick_probe = None;
            return;
        }
        let Some(probe) = &self.tab_pick_probe else { return };
        let result = probe.0.try_recv();
        if matches!(result, Err(TryRecvError::Empty)) {
            return;
        }
        self.tab_pick_probe = None;
        let Ok(directories) = result else { return };
        let updates: Vec<_> = directories.into_iter().filter_map(|dir| {
            let tab = self.inactive_tabs().find(|tab| tab.key == dir.key && tab.focus == dir.pane)?;
            let pane = self.panes.get(&dir.pane)?;
            (pane.exited.is_none() && pane.pid == Some(dir.pid)).then(|| self.tab_pick(tab, Some(&dir.cwd)))
        }).collect();
        let Some(overlay) = self.overlay.as_mut() else { return };
        let selected = overlay.selected_value();
        let mut changed = false;
        for update in updates {
            if let Some(pick) = overlay.items.iter_mut().find(|pick| pick.value == update.value && **pick != update) {
                *pick = update;
                changed = true;
            }
        }
        if changed {
            overlay.refresh_filter();
            if let Some(index) = overlay.shown.iter().position(|(i, _)| Some(&overlay.items[*i].value) == selected.as_ref()) {
                overlay.select(index);
            }
        }
    }
}

#[cfg(test)]
#[path = "../test/tab_picks.rs"]
mod tests;
