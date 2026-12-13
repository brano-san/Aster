use crate::app::{App, Effect};
use crate::i18n::{t, tf};
use crate::overlay::{OverlayKind, Pick};
use crate::panes::PaneId;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    #[serde(flatten)]
    pub command: aster_vt::CompletedCommand,
    pub profile: String,
    pub host: Option<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct HistorySearch {
    pub entries: Arc<Vec<Entry>>,
    pub cwd: Option<String>,
    pub profile: String,
    pub request: u64,
}

impl HistorySearch {
    fn ranked(&self, query: &str, now: u64) -> Vec<usize> {
        let query = query.to_lowercase();
        let tokens: Vec<_> = query.split_whitespace().collect();
        let mut scores: HashMap<&str, (f64, usize)> = HashMap::new();
        for (i, entry) in self.entries.iter().enumerate() {
            let cmd = &entry.command;
            if !tokens.iter().all(|token| match token.split_once(':') {
                Some(("host", host)) => entry.host.as_ref().is_some_and(|s| s.to_lowercase().contains(host)),
                Some(("profile", profile)) => entry.profile.to_lowercase().contains(profile),
                Some(("cwd", path)) => cmd.timing.cwd.as_ref().is_some_and(|s| s.to_lowercase().contains(path)),
                Some(("exit", "!0")) => cmd.exit.is_some_and(|code| code != 0),
                Some(("exit", value)) => value.parse::<i32>().is_ok_and(|code| cmd.exit == Some(code)),
                _ => cmd.text.to_lowercase().contains(token),
            }) { continue; }
            let days = now.saturating_sub(cmd.timing.started) as f64 / 86400.0;
            let cwd = if self.cwd.is_some() && self.cwd == cmd.timing.cwd { 2.0 } else { 1.0 };
            let profile = if self.profile == entry.profile { 1.5 } else { 1.0 };
            let score = scores.entry(&cmd.text).or_insert((0.0, i));
            score.0 += 2.0f64.powf(-days / 30.0) * cwd * profile;
            if cmd.timing.started >= self.entries[score.1].command.timing.started { score.1 = i; }
        }
        let mut rows: Vec<_> = scores.into_values().collect();
        rows.sort_by(|(a, i), (b, j)| b.total_cmp(a).then_with(|| self.entries[*j].command.timing.started.cmp(&self.entries[*i].command.timing.started)).then(j.cmp(i)));
        rows.into_iter().map(|(_, i)| i).collect()
    }

    pub fn picks(&self, query: &str) -> Vec<Pick> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        self.ranked(query, now).into_iter().map(|i| {
            let entry = &self.entries[i];
            let cmd = &entry.command;
            let status = cmd.exit.map(|code| format!("{} {code}", t("Exit code")));
            let hint = [Some(entry.profile.as_str()), entry.host.as_deref(), cmd.timing.cwd.as_deref(), status.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(" · ");
            Pick { label: cmd.text.lines().collect::<Vec<_>>().join(" "), value: i.to_string(), hint, ..Default::default() }
        }).collect()
    }
}

impl App {
    pub(crate) fn record_command(&mut self, pane: PaneId, mut command: aster_vt::CompletedCommand) {
        let Some(p) = self.panes.get(&pane) else { return };
        if !self.config.terminal.command_history || p.profile.private || p.profile.viewer || command.text.trim().is_empty() { return; }
        let host = p.profile.ssh.as_deref().and_then(crate::ssh::parse_target).map(|target| self.redact_output(target.host));
        command.text = self.redact_output(command.text);
        command.timing.cwd = command.timing.cwd.map(|dir| self.redact_output(dir));
        self.effects.push(Effect::AppendHistory(Entry { command, profile: self.redact_output(p.profile.name.clone()), host }));
    }

    pub(crate) fn search_history(&mut self) {
        let Some(id) = self.focused_pane() else { return };
        let Some(pane) = self.panes.get(&id) else { return };
        let request = crate::search_sessions::next_id();
        let search = HistorySearch { entries: Default::default(), cwd: pane.terminal.lock().cwd().map(str::to_owned), profile: self.redact_output(pane.profile.name.clone()), request };
        self.open_overlay(OverlayKind::SavedCommands(id));
        self.overlay.as_mut().unwrap().history = Some(search);
        self.effects.push(Effect::ReadHistory(request));
    }

    pub fn history_loaded(&mut self, request: u64, result: Result<Vec<Entry>, String>) {
        let Some(overlay) = self.overlay.as_mut() else { return };
        let Some(history) = overlay.history.as_mut().filter(|h| h.request == request) else { return };
        match result {
            Ok(entries) => { history.entries = Arc::new(entries); overlay.refresh_filter(); self.dirty = true; }
            Err(error) => self.command_history_error(&error),
        }
    }

    pub fn command_history_error(&mut self, error: &str) {
        self.output_notice(&tf("Command history: {error}", &[("error", error)]));
    }

    pub(crate) fn choose_saved_command(&mut self, pane: PaneId, value: &str, copy: bool, run: bool) {
        let text = self.overlay.as_ref().and_then(|o| o.history.as_ref()).and_then(|h| h.entries.get(value.parse::<usize>().ok()?)).map(|e| e.command.text.clone());
        self.close_overlay();
        if let Some(text) = text {
            if copy { self.effects.push(Effect::SetClipboard(self.redact_output(text))); }
            else {
                self.send_paste(pane, &text, 0, 0);
                if run { self.write(pane, vec![b'\r']); }
            }
        }
    }
}

#[cfg(test)]
#[path = "../test/command_history.rs"]
mod tests;
