use crate::app::{App, Shared};
use crate::file_viewer::Document;
use crate::panes::PaneId;
use crate::profile::Profile;
use crate::quick_connect::{Provider, QuickTarget};
use std::sync::Arc;

pub struct CliPane {
    pub id: PaneId,
    pub tab: u64,
    pub process: String,
    pub title: String,
    pub profile: String,
    pub cwd: Option<String>,
    pub pid: Option<u32>,
    terminal: Shared,
    patterns: Option<Arc<crate::secret_mask::Patterns>>,
    document: Option<Arc<Document>>,
}

impl CliPane {
    pub fn user_vars(&self) -> std::collections::BTreeMap<String, String> { self.terminal.lock().user_vars().clone() }

    pub fn json(&self, window: u64, probe: impl FnOnce(u32) -> Option<String>) -> serde_json::Value {
        serde_json::json!({ "id": format!("{window}:{}", self.id), "window": window, "tab": self.tab, "title": self.title,
            "profile": self.profile, "cwd": self.folder(probe), "process": self.process, "pid": self.pid, "user_vars": self.user_vars() })
    }

    pub fn folder(&self, probe: impl FnOnce(u32) -> Option<String>) -> String {
        let reported = self.terminal.lock().cwd().map(str::to_owned);
        reported.or_else(|| self.pid.and_then(probe)).or_else(|| self.cwd.clone()).unwrap_or_default()
    }

    pub fn text(&self, count: Option<usize>) -> String {
        let Some(patterns) = &self.patterns else { return self.raw_text(count) };
        if count == Some(0) { return String::new(); }
        let content = if self.document.is_some() { self.raw_text(None) } else { self.terminal.lock().protected_buffer_text() };
        let masked = patterns.redact(&content);
        let Some(n) = count else { return masked };
        let text = if self.document.is_some() { masked.as_str() } else { masked.trim_end() };
        let mut lines: Vec<_> = text.lines().rev().take(n).collect();
        lines.reverse();
        lines.join("\n")
    }

    pub fn raw_text(&self, count: Option<usize>) -> String {
        if count == Some(0) { return String::new(); }
        if let Some(doc) = self.document.as_deref() {
            let Document::Text(text) = doc else { return String::new() };
            let content = text.source_text();
            return count.map_or_else(|| content.to_owned(), |count| {
                let mut lines: Vec<_> = content.lines().rev().take(count).collect();
                lines.reverse();
                lines.join("\n")
            });
        }
        let terminal = self.terminal.lock();
        count.map_or_else(|| terminal.buffer_text(), |n| terminal.tail_lines(n).join("\n"))
    }
}

impl App {
    pub fn cli_focused_id(&self) -> Option<PaneId> { self.focused_pane().filter(|id| self.panes.contains_key(id)) }

    pub fn cli_target(&self, id: u64, tab: bool) -> bool {
        self.all_tabs().any(|t| if tab { t.key == id } else { t.root.contains(id) && self.panes.get(&id).is_some_and(|p| !p.profile.private) })
    }

    pub fn cli_focus(&mut self, pane: PaneId) -> bool {
        if !self.cli_target(pane, false) || !self.activate_workspace_for_pane(pane) { return false; }
        let Some(index) = self.tabs.iter().position(|tab| tab.root.contains(pane)) else { return false };
        self.activate(index);
        self.focus_pane(pane);
        self.dirty = true;
        true
    }

    pub fn cli_close(&mut self, pane: PaneId) {
        if self.cli_focus(pane) { self.request_close(crate::close::CloseTarget::Pane(pane)); }
    }

    pub fn cli_tab_label(&mut self, id: u64, value: &str, color: bool) {
        if let Some(tab) = self.all_tabs_mut().find(|t| t.key == id) {
            let field = if color { &mut tab.color } else { &mut tab.title };
            *field = (!value.trim().is_empty()).then(|| value.trim().to_owned());
        }
        self.dirty = true;
    }

    pub fn cli_writable(&self, pane: PaneId) -> bool {
        self.panes.get(&pane).is_some_and(|p| !p.read_only && !p.profile.viewer && !p.profile.private && !p.task_paused && !p.disconnected && p.exited.is_none())
            && !self.pane_connecting(pane) && self.mux_source(pane) != Some(pane)
    }

    pub fn cli_send_policy(&self, pane: PaneId, force: bool) -> Option<bool> {
        if self.is_read_only(pane) { return None; }
        let private = self.ssh_auth.contains_key(&pane) || self.password_prompt(pane).is_some_and(|p| !p.offer)
            || self.terminal(pane).is_some_and(|t| { let vt = t.lock(); vt.private_input() || aster_proto::prompt::is_password_prompt(&vt.prompt_line().0) });
        (!private || force).then_some(private)
    }

    pub fn cli_send(&mut self, pane: PaneId, payload: String) {
        if payload.len() <= crate::paste_stream::THRESHOLD { self.write(pane, payload.into_bytes()); }
        else { self.stream_paste_payload(pane, payload, false, 0, 0); }
    }

    pub fn cli_split(&mut self, pane: PaneId, down: bool, named: Option<&str>, command: &[String]) -> Option<PaneId> {
        if self.multiplexers.routes.contains_key(&pane) { return None; }
        let mut profile = match named {
            Some(name) => self.find_profile(name)?,
            None if !command.is_empty() => self.default_profile()?,
            None => self.panes.get(&pane).filter(|p| !p.profile.viewer).map(|p| p.source_profile.clone()).or_else(|| self.default_profile())?,
        };
        let mut remote = None;
        if let Some((program, args)) = command.split_first() {
            if profile.layout.is_some() { return None; }
            if profile.ssh.is_some() || profile.socket.is_some() || profile.serial.is_some() {
                remote = Some(aster_proto::quote::quote_paths(command, aster_proto::quote::ShellKind::Unix));
            } else {
                profile.command.clone_from(program);
                profile.args = args.to_vec();
                profile.hold = true;
            }
        }
        if !self.cli_focus(pane) { return None; }
        self.split_with(if down { crate::panes::Side::Bottom } else { crate::panes::Side::Right }, profile);
        let id = self.focused_pane().filter(|id| *id != pane)?;
        let p = self.panes.get_mut(&id)?;
        if let Some(mut shell) = remote {
            if p.profile.ssh.is_some() && self.config.ssh.client != crate::config::SshClient::Native {
                let launch = p.pending.as_mut()?;
                launch.args.clone_from(&p.profile.args);
                launch.args.push(shell);
            } else {
                shell.push('\r');
                if p.profile.ssh.is_some() { p.on_ssh_connect = Some(shell); } else { self.write(id, shell.into_bytes()); }
            }
        } else if !command.is_empty() {
            let launch = p.pending.as_mut()?;
            launch.args = command[1..].to_vec();
            p.task_launch = Some(Box::new(launch.clone()));
        }
        Some(id)
    }

    pub fn cli_panes(&self) -> Vec<CliPane> {
        let mut rows = Vec::new();
        for tab in self.all_tabs() {
            let title = self.public_tab_title(tab);
            for id in tab.root.panes() {
                if let Some(p) = self.panes.get(&id).filter(|p| !p.profile.private) {
                    rows.push(CliPane { id, tab: tab.key, process: p.status.program.clone().unwrap_or_else(|| p.profile.command.clone()), title: title.clone(), profile: p.source_profile.name.clone(), cwd: p.profile.cwd.clone(),
                        pid: p.cwd_probe_pid(), terminal: p.terminal.clone(), patterns: self.secret_patterns.clone(), document: self.file_viewers.get(&id).map(|v| v.document.clone()) });
                }
            }
        }
        rows
    }

    pub fn cli_recent(&self) -> Vec<&Profile> {
        self.recent.iter().filter_map(|id| self.profiles.iter().find(|p| &p.id == id && self.config.profile_in_picker(p)))
            .take(self.config.terminal.recent_profiles).collect()
    }

    pub fn open_recent_profile(&mut self, n: usize) -> bool {
        let Some(profile) = n.checked_sub(1).and_then(|i| self.cli_recent().get(i).copied()).cloned() else {
            self.toast(crate::i18n::tf("No recent profile at position {number}", &[("number", &n.to_string())]), crate::app::TOAST);
            return false;
        };
        self.note_recent(&profile.id);
        self.open_tab(profile);
        true
    }

    pub fn cli_quick_connect(&mut self, provider: Provider, address: &str) -> bool {
        let parsed = QuickTarget::parse(address, Some(provider), self.ssh.is_some()).and_then(|(target, _)| {
            let actual = match &target {
                QuickTarget::Ssh(_) => Provider::Ssh,
                QuickTarget::Socket(a) if a.protocol == aster_proto::address::Protocol::Telnet => Provider::Telnet,
                QuickTarget::Socket(_) => Provider::Tcp,
                QuickTarget::Serial { .. } => Provider::Serial,
            };
            (actual == provider).then(|| target.profile(self.ssh.as_deref())).flatten()
        });
        let Some(profile) = parsed else {
            self.toast(crate::i18n::t("Invalid quick-connect address for this protocol").into(), crate::app::TOAST);
            return false;
        };
        self.open_tab(profile);
        true
    }
}

#[cfg(test)]
#[path = "../test/cli_panes.rs"]
mod tests;
