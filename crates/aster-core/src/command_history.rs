use crate::app::{App, Effect};
use crate::i18n::{t, tf};
use crate::overlay::{OverlayKind, Pick};
use crate::panes::PaneId;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{self, Write};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    #[serde(flatten)]
    pub command: aster_vt::CompletedCommand,
    pub profile: String,
    pub host: Option<String>,
}

pub fn write_jsonl<'a>(out: impl Write, rows: impl IntoIterator<Item = &'a Entry>) -> io::Result<()> {
    let mut out = io::BufWriter::with_capacity(64 * 1024, out);
    for entry in rows {
        serde_json::to_writer(&mut out, entry)?;
        out.write_all(b"\n")?;
    }
    out.flush()
}

#[derive(Clone, Debug)]
struct Prepared {
    group: usize,
    command: Option<Box<str>>,
    host: Option<Box<str>>,
    profile: Option<Box<str>>,
    cwd: Option<Box<str>>,
    boost: f64,
}

fn folded(text: &str) -> Option<Box<str>> {
    if text.is_ascii() && !text.bytes().any(|b| b.is_ascii_uppercase()) { return None; }
    let lower = text.to_lowercase();
    (lower != text).then(|| lower.into_boxed_str())
}

enum Filter<'a> {
    Host(&'a str),
    Profile(&'a str),
    Cwd(&'a str),
    Failure,
    Exit(Option<i32>),
    Text(&'a str),
}

impl<'a> Filter<'a> {
    fn parse(token: &'a str) -> Self {
        match token.split_once(':') {
            Some(("host", host)) => Self::Host(host),
            Some(("profile", profile)) => Self::Profile(profile),
            Some(("cwd", path)) => Self::Cwd(path),
            Some(("exit", "!0")) => Self::Failure,
            Some(("exit", value)) => Self::Exit(value.parse().ok()),
            _ => Self::Text(token),
        }
    }

    fn accepts(&self, row: &Prepared, entry: &Entry) -> bool {
        let cmd = &entry.command;
        match *self {
            Self::Host(host) => row.host.as_deref().or(entry.host.as_deref()).is_some_and(|s| s.contains(host)),
            Self::Profile(profile) => row.profile.as_deref().unwrap_or(&entry.profile).contains(profile),
            Self::Cwd(path) => row.cwd.as_deref().or(cmd.timing.cwd.as_deref()).is_some_and(|s| s.contains(path)),
            Self::Failure => cmd.exit.is_some_and(|code| code != 0),
            Self::Exit(code) => code.is_some() && code == cmd.exit,
            Self::Text(text) => row.command.as_deref().unwrap_or(&cmd.text).contains(text),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct HistorySearch {
    pub entries: Arc<Vec<Entry>>,
    pub cwd: Option<String>,
    pub profile: String,
    pub request: u64,
    prepared: Arc<[Prepared]>,
    groups: usize,
    now: Option<u64>,
    weights: Vec<f64>,
    positions: Vec<usize>,
    language: &'static str,
}

impl HistorySearch {
    fn prepare(&mut self) {
        let mut groups = HashMap::new();
        self.prepared = self.entries.iter().map(|entry| {
            let cmd = &entry.command;
            let index = groups.len();
            let cwd = if self.cwd.is_some() && self.cwd == cmd.timing.cwd { 2.0 } else { 1.0 };
            let profile = if self.profile == entry.profile { 1.5 } else { 1.0 };
            Prepared {
                group: *groups.entry(cmd.text.as_str()).or_insert(index),
                command: folded(&cmd.text),
                host: entry.host.as_deref().and_then(folded),
                profile: folded(&entry.profile),
                cwd: cmd.timing.cwd.as_deref().and_then(folded),
                boost: cwd * profile,
            }
        }).collect();
        self.groups = groups.len();
        self.now = None;
        self.language = "";
        self.positions = vec![usize::MAX; self.entries.len()];
    }

    fn ranked(&mut self, query: &str, now: u64) -> Vec<usize> {
        if self.now != Some(now) {
            self.weights.clear();
            self.weights.extend(self.entries.iter().zip(self.prepared.iter()).map(|(entry, row)| {
                let days = now.saturating_sub(entry.command.timing.started) as f64 / 86400.0;
                2.0f64.powf(-days / 30.0) * row.boost
            }));
            self.now = Some(now);
        }
        let query = query.to_lowercase();
        let filters: Vec<_> = query.split_whitespace().map(Filter::parse).collect();
        let mut rows = vec![(0.0, usize::MAX); self.groups];
        for (i, (entry, row)) in self.entries.iter().zip(self.prepared.iter()).enumerate() {
            if !filters.iter().all(|filter| filter.accepts(row, entry)) { continue; }
            let score = &mut rows[row.group];
            score.0 += self.weights[i];
            if score.1 == usize::MAX || entry.command.timing.started >= self.entries[score.1].command.timing.started { score.1 = i; }
        }
        rows.retain(|&(_, i)| i != usize::MAX);
        rows.sort_by(|(a, i), (b, j)| b.total_cmp(a).then_with(|| self.entries[*j].command.timing.started.cmp(&self.entries[*i].command.timing.started)).then(j.cmp(i)));
        rows.into_iter().map(|(_, i)| i).collect()
    }

    pub fn filter(&mut self, query: &str, items: &mut Vec<Pick>, shown: &mut Vec<(usize, Vec<std::ops::Range<usize>>)>) {
        let language = crate::i18n::language();
        if self.language != language {
            self.language = language;
            self.positions.fill(usize::MAX);
            items.clear();
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        shown.clear();
        for i in self.ranked(query, now) {
            let at = &mut self.positions[i];
            if *at == usize::MAX {
                *at = items.len();
                let entry = &self.entries[i];
                let cmd = &entry.command;
                let status = cmd.exit.map(|code| format!("{} {code}", t("Exit code")));
                let hint = [Some(entry.profile.as_str()), entry.host.as_deref(), cmd.timing.cwd.as_deref(), status.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(" · ");
                items.push(Pick { label: cmd.text.lines().collect::<Vec<_>>().join(" "), value: i.to_string(), hint, ..Default::default() });
            }
            shown.push((*at, Vec::new()));
        }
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
        let search = HistorySearch { cwd: pane.terminal.lock().cwd().map(str::to_owned), profile: self.redact_output(pane.profile.name.clone()), request, ..Default::default() };
        self.open_overlay(OverlayKind::SavedCommands(id));
        self.overlay.as_mut().unwrap().history = Some(search);
        self.effects.push(Effect::ReadHistory(request));
    }

    pub fn history_loaded(&mut self, request: u64, result: Result<Vec<Entry>, String>) {
        let Some(overlay) = self.overlay.as_mut() else { return };
        let Some(history) = overlay.history.as_mut().filter(|h| h.request == request) else { return };
        match result {
            Ok(entries) => { history.entries = Arc::new(entries); history.prepare(); overlay.refresh_filter(); self.dirty = true; }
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
