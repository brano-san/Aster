use crate::app::{App, Effect, TOAST};
use crate::i18n::{t, tf};
use crate::overlay::{Overlay, OverlayKind, Pick};
use crate::panes::PaneId;
use crate::session::ProfileLayout;
use std::collections::BTreeMap;

#[derive(Clone, Debug)]
pub struct Detached {
    pub id: u64,
    pub title: String,
    pub profile_id: Option<String>,
    pub cwd: String,
}

#[derive(Clone)]
enum Target { Shell(Detached), Snapshot(String), Workspace(Option<String>) }

#[derive(Default)]
pub(crate) struct Manager {
    shells: Vec<Detached>,
    selected: Option<Target>,
    request: u64,
    loading: bool,
    error: Option<String>,
    resume: BTreeMap<PaneId, u64>,
}

fn pick(label: String, value: &str, group: &str) -> Pick {
    Pick { label, value: value.to_owned(), group: group.to_owned(), ..Pick::default() }
}

impl App {
    pub(crate) fn open_session_manager(&mut self, kill: Option<u64>) {
        self.manager.request = self.manager.request.wrapping_add(1);
        self.manager.selected = None;
        self.manager.loading = true;
        self.manager.error = None;
        self.manager.shells.clear();
        self.open_overlay(OverlayKind::Sessions);
        self.push(Effect::ManagedSessions { request: self.manager.request, kill });
    }

    pub fn managed_sessions(&mut self, request: u64, result: Result<Vec<Detached>, String>) {
        if self.manager.request != request { return; }
        self.manager.loading = false;
        match result {
            Ok(mut rows) => { rows.sort_by_key(|s| s.id); self.manager.shells = rows; }
            Err(error) => self.manager.error = Some(error),
        }
        if self.overlay.as_ref().is_some_and(|o| o.kind == OverlayKind::Sessions) {
            let rows = self.session_manager_rows();
            self.overlay.as_mut().unwrap().replace_results(rows);
            self.dirty = true;
        }
    }

    pub(crate) fn session_manager_rows(&self) -> Vec<Pick> {
        let group = t("Detached shells");
        let mut rows: Vec<_> = self.manager.shells.iter().map(|s| Pick { hint: s.cwd.clone(), ..pick(s.title.clone(), &format!("h:{}", s.id), group) }).collect();
        if rows.is_empty() {
            let message = self.manager.error.as_deref().unwrap_or_else(|| if self.manager.loading { t("Loading") } else { t("No detached shells") });
            rows.push(Pick { disabled: true, ..pick(message.into(), "", group) });
        }
        let group = t("Saved window snapshots");
        rows.extend(self.config.snapshots.iter().map(|s| pick(s.name.clone(), &format!("s:{}", s.name), group)));
        if self.config.snapshots.is_empty() { rows.push(Pick { disabled: true, ..pick(t("No saved snapshots").into(), "", group) }); }
        rows.extend(self.workspace_picks().into_iter().map(|p| Pick { value: format!("w:{}", p.value), group: t("Workspaces").into(), ..p }));
        rows
    }

    pub(crate) fn choose_managed_session(&mut self, value: &str) {
        let target = if let Some(id) = value.strip_prefix("h:").and_then(|s| s.parse::<u64>().ok()) {
            self.manager.shells.iter().find(|s| s.id == id).cloned().map(Target::Shell)
        } else if let Some(name) = value.strip_prefix("s:") { Some(Target::Snapshot(name.to_owned())) }
        else if let Some(index) = value.strip_prefix("w:") {
            if index.is_empty() { Some(Target::Workspace(self.workspace.clone())) } else {
                index.parse::<usize>().ok().and_then(|i| self.workspaces.get(i)).map(|w| Target::Workspace(w.name.clone()))
            }
        } else { None };
        let Some(target) = target else { return };
        let mut rows = vec![pick(t("Resume").into(), "resume", ""), pick(t("Start new").into(), "new", "")];
        match &target {
            Target::Shell(_) => rows.push(pick(t("Kill").into(), "kill", "")),
            Target::Snapshot(_) => rows.push(pick(t("Delete").into(), "delete", "")),
            Target::Workspace(_) => {}
        }
        self.manager.selected = Some(target);
        self.overlay = Some(Overlay::new(OverlayKind::SessionActions, rows).opened(self.clock()));
        self.dirty = true;
    }

    pub(crate) fn managed_session_action(&mut self, value: &str) {
        let Some(target) = self.manager.selected.clone() else { return };
        if value == "kill" && matches!(target, Target::Shell(_)) {
            let mut overlay = Overlay::new(OverlayKind::KillSession, vec![pick(t("Cancel").into(), "cancel", ""), pick(t("Kill").into(), "confirm", "")]).opened(self.clock());
            if let Target::Shell(shell) = target { overlay.question = Some(tf("End detached shell {name}?", &[("name", &shell.title)])); }
            self.overlay = Some(overlay);
            self.dirty = true;
            return;
        }
        self.overlay = None;
        match target {
            Target::Shell(s) if value == "confirm" => self.open_session_manager(Some(s.id)),
            Target::Shell(s) if matches!(value, "new" | "resume") => {
                let source = self.profiles.iter().find(|p| p.is_local() && p.layout.is_none() && s.profile_id.as_ref().map_or_else(|| p.name == s.title, |id| &p.id == id)).cloned();
                let profile = source.or_else(|| (value == "resume").then(|| self.default_profile()).flatten().filter(|p| p.is_local()));
                if let Some(profile) = profile {
                    self.open_tab_at(profile, (!s.cwd.is_empty()).then_some(s.cwd));
                    if let Some(pane) = self.focused_pane().filter(|_| value == "resume") {
                        if let Some(p) = self.panes.get_mut(&pane) { p.drop_elevation(); }
                        self.manager.resume.insert(pane, s.id);
                    }
                } else { self.toast(tf("Profile unavailable: {profile}", &[("profile", &s.title)]), TOAST); }
            }
            Target::Snapshot(name) => {
                if let Some(i) = self.config.snapshots.iter().position(|s| s.name == name) {
                    match value {
                        "resume" => self.open_snapshot(i),
                        "delete" => { self.forget_snapshot(i); self.open_overlay(OverlayKind::Sessions); }
                        "new" => {
                            let s = &self.config.snapshots[i];
                            if let Some(tab) = s.tabs.first().or_else(|| s.windows.iter().find_map(|w| w.tabs.first())) {
                                let mut layout = &tab.layout;
                                while let ProfileLayout::Split { a, .. } = layout { layout = a; }
                                if let ProfileLayout::Pane { profile, cwd, .. } = layout {
                                    if let Some(p) = self.find_profile(profile) { self.open_tab_at(p, cwd.clone()); }
                                    else { self.toast(tf("Profile unavailable: {profile}", &[("profile", profile)]), TOAST); }
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            Target::Workspace(name) if matches!(value, "new" | "resume") => {
                if self.workspace != name {
                    let Some(i) = self.workspaces.iter().position(|w| w.name == name) else { return };
                    self.choose_workspace(&i.to_string());
                }
                if value == "new" {
                    let profile = self.focused_pane().and_then(|id| self.panes.get(&id)).filter(|p| !p.profile.viewer).map(|p| p.source_profile.clone()).or_else(|| self.default_profile());
                    let cwd = self.focused_pane().and_then(|id| self.terminal(id)?.lock().cwd().map(str::to_owned));
                    if let Some(p) = profile { self.open_tab_at(p, cwd); }
                }
            }
            _ => self.open_overlay(OverlayKind::Sessions),
        }
        self.dirty = true;
    }

    pub(crate) fn move_managed_resume(&mut self, pane: PaneId, dest: &mut App) {
        if let Some(session) = self.take_managed_resume(pane) { dest.manager.resume.insert(pane, session); }
    }

    pub fn has_managed_resume(&self) -> bool { !self.manager.resume.is_empty() }

    pub fn take_managed_resume(&mut self, pane: PaneId) -> Option<u64> { self.manager.resume.remove(&pane) }
}

pub fn resume_timeout() -> &'static str { t("Wait for the shell to reconnect and try restarting again") }

#[cfg(test)]
#[path = "../test/session_manager.rs"]
mod tests;
