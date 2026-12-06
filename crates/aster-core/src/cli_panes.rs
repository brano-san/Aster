use crate::app::{App, Shared};
use crate::file_viewer::Document;
use crate::panes::PaneId;
use crate::profile::Profile;
use crate::quick_connect::{Provider, QuickTarget};
use std::sync::Arc;

pub struct CliPane {
    pub id: PaneId,
    pub title: String,
    pub profile: String,
    pub cwd: Option<String>,
    pub pid: Option<u32>,
    terminal: Shared,
    document: Option<Arc<Document>>,
}

impl CliPane {
    pub fn folder(&self, probe: impl FnOnce(u32) -> Option<String>) -> String {
        let reported = self.terminal.lock().cwd().map(str::to_owned);
        reported.or_else(|| self.pid.and_then(probe)).or_else(|| self.cwd.clone()).unwrap_or_default()
    }

    pub fn text(&self, count: Option<usize>) -> String {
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
    pub fn cli_panes(&self) -> Vec<CliPane> {
        let mut rows = Vec::new();
        for tab in self.all_tabs() {
            let title = self.title_for_tab(tab);
            for id in tab.root.panes() {
                if let Some(p) = self.panes.get(&id).filter(|p| !p.profile.private) {
                    rows.push(CliPane { id, title: title.clone(), profile: p.source_profile.name.clone(), cwd: p.profile.cwd.clone(),
                        pid: p.cwd_probe_pid(), terminal: p.terminal.clone(), document: self.file_viewers.get(&id).map(|v| v.document.clone()) });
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
