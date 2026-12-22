use crate::app::{App, Effect, Pane, Tab, TOAST};
use crate::i18n::{t, tf};
use crate::notices::Toast;
use crate::panes::{Node, PaneId};
use crate::profile::Profile;

impl Tab {
    fn attach_viewer(&mut self, panes: &std::collections::HashMap<PaneId, Pane>, at: PaneId, viewer: PaneId) -> bool {
        if !self.root.split(at, crate::panes::Side::Right, viewer) { return false; }
        self.include_output_tree(panes, &Node::Leaf(viewer));
        self.focus = viewer;
        self.zoomed = None;
        true
    }
}

fn viewer_text(text: &str) -> std::borrow::Cow<'_, str> {
    let text = text.trim_end_matches(['\r', '\n']);
    let mut start = 0;
    let mut output = String::new();
    for (at, _) in text.match_indices('\n') {
        if at != 0 && text.as_bytes()[at - 1] == b'\r' { continue; }
        if start == 0 { output.reserve(text.len() + text.len() / 16); }
        output.push_str(&text[start..at]);
        output.push_str("\r\n");
        start = at + 1;
    }
    if start == 0 { return text.into(); }
    output.push_str(&text[start..]);
    output.into()
}

pub fn command_markdown(command: &str, status: Option<i32>, output: &str) -> String {
    let longest = output.split(|c| c != '`').map(str::len).max().unwrap_or(0).max(command.split(|c| c != '`').map(str::len).max().unwrap_or(0));
    let fence = "`".repeat((longest + 1).max(3));
    let mut text = format!("{fence}console\n");
    if !command.trim().is_empty() {
        text.push_str(&format!("$ {}\n", command.trim()));
    }
    let body = output.trim_end_matches(['\r', '\n']);
    if !body.is_empty() {
        text.push_str(body);
        text.push('\n');
    }
    text.push_str(&fence);
    text.push('\n');
    if let Some(code) = status {
        text.push_str(&format!("\nExit code: {code}\n"));
    }
    text
}

pub(crate) fn next_bookmark(bookmarks: &std::collections::BTreeSet<u64>, current: Option<u64>, older: bool) -> Option<u64> {
    use std::ops::Bound::{Excluded, Unbounded};
    if older {
        current.and_then(|id| bookmarks.range(..id).next_back()).or_else(|| bookmarks.last()).copied()
    } else {
        current.and_then(|id| bookmarks.range((Excluded(id), Unbounded)).next()).or_else(|| bookmarks.first()).copied()
    }
}

#[derive(Default)]
pub(crate) struct Bookmarks {
    pub(crate) ids: std::collections::BTreeSet<u64>,
    current: Option<u64>,
}

impl App {
    fn prune_bookmarks(&mut self, pane: PaneId, candidate: Option<u64>) -> Option<u64> {
        let terminal = self.panes.get(&pane)?.terminal.lock();
        if let Some(marks) = self.command_bookmarks.get_mut(&pane) {
            marks.ids.retain(|&id| terminal.command_bounds(id).is_some());
            if marks.current.is_some_and(|id| !marks.ids.contains(&id)) { marks.current = None; }
        }
        if let Some(id) = candidate { terminal.command_bounds(id)?; }
        Some(terminal.seq())
    }

    pub(crate) fn is_bookmarked(&self, pane: PaneId, id: u64) -> bool {
        self.command_bookmarks.get(&pane).is_some_and(|marks| marks.ids.contains(&id))
    }

    pub(crate) fn toggle_command_bookmark(&mut self, pane: PaneId, value: &str) {
        let Some(id) = value.parse::<u64>().ok() else { return };
        let Some(seq) = self.prune_bookmarks(pane, Some(id)) else {
            return self.output_notice(t("This command is no longer in the buffer"));
        };
        let marks = self.command_bookmarks.entry(pane).or_default();
        if !marks.ids.remove(&id) {
            marks.ids.insert(id);
        }
        let marked = marks.ids.contains(&id);
        self.refresh_history_overlay(pane, seq, value, marked);
        self.dirty = true;
    }

    pub(crate) fn jump_bookmark(&mut self, older: bool) {
        let Some(pane) = self.focused_pane() else { return };
        self.prune_bookmarks(pane, None);
        let Some(marks) = self.command_bookmarks.get(&pane).filter(|marks| !marks.ids.is_empty()) else {
            return self.output_notice(t("No bookmarked commands in this pane"));
        };
        let Some(target) = next_bookmark(&marks.ids, marks.current, older) else { return };
        if self.reveal_command_output(pane, target) {
            if let Some(marks) = self.command_bookmarks.get_mut(&pane) {
                marks.current = Some(target);
            }
            self.dirty = true;
        }
    }

    fn read_command(&mut self, pane: PaneId, value: &str) -> Option<(u64, aster_vt::CommandSummary, String)> {
        let id = value.parse().ok()?;
        let terminal = self.terminal(pane)?;
        let result = {
            let terminal = terminal.lock();
            terminal.command_summary(id).zip(terminal.command_output(id))
        };
        if result.is_none() { self.output_notice(t("This command is no longer in the buffer")); }
        result.map(|(entry, output)| (id, entry, output))
    }

    pub(crate) fn export_command_markdown(&mut self, pane: PaneId, value: &str) {
        let Some((id, entry, output)) = self.read_command(pane, value) else { return };
        self.overlay = None;
        self.push(Effect::OpenText { name: format!("command-{id}.md"), text: command_markdown(&self.redact_output(entry.command), entry.status, &self.redact_output(output)) });
        self.dirty = true;
    }

    pub fn export_failed(&mut self, file: &str, error: &str) {
        self.toast(tf("Cannot write {file}: {error}", &[("file", file), ("error", error)]), TOAST);
    }

    pub(crate) fn open_command_in_tab(&mut self, pane: PaneId, value: &str) { self.open_command_view(pane, value, false); }

    pub(crate) fn open_command_view(&mut self, pane: PaneId, value: &str, split: bool) {
        let Some((id, entry, output)) = self.read_command(pane, value) else { return };
        let title = if entry.command.trim().is_empty() { tf("Command {number}", &[("number", &id.to_string())]) } else { entry.command.split_whitespace().collect::<Vec<_>>().join(" ") };
        self.overlay = None;
        self.open_view(title, &output, split.then_some(pane));
    }

    pub fn open_welcome(&mut self) {
        use crate::keymap::Action;
        let mut lines = vec![t("Welcome to Aster").to_owned(), String::new()];
        for action in [Action::CommandSelector, Action::NewTab, Action::ProfileSelector, Action::SplitRight, Action::SplitBottom, Action::Settings, Action::Search] {
            lines.push(tf("{action} — {keys}", &[("action", &action.label()), ("keys", &self.shortcut_text(action))]));
        }
        lines.push(String::new());
        if let Some(path) = self.config_path.as_deref() {
            let path: String = path.chars().filter(|c| !c.is_control()).collect();
            lines.push(tf("Configuration file: {path}", &[("path", &path)]));
        }
        lines.push(t("Choose Open settings in the command selector to customize Aster.").to_owned());
        let focus = self.focused_pane();
        self.open_viewer_tab(t("Welcome").to_owned(), &lines.join("\n"));
        if let Some(index) = self.tabs.iter().position(|tab| Some(tab.focus) == focus) { self.activate(index); }
    }

    pub(crate) fn open_output_in_split(&mut self) {
        if self.files.is_some() { return self.view_selected_in_split(); }
        let Some(pane) = self.focused_pane() else { return };
        if self.panes.get(&pane).is_some_and(|p| p.profile.viewer) && self.tabs[self.active].root == Node::Leaf(pane) {
            let target = {
                let rank = self.mru.ranks();
                self.tabs.iter().enumerate().filter(|(i, tab)| *i != self.active && self.panes.contains_key(&tab.focus) && !self.multiplexers.routes.contains_key(&tab.focus))
                    .min_by_key(|(_, tab)| rank(tab.key)).map(|(i, _)| i)
            };
            if let Some(index) = target {
                let tab = &mut self.tabs[index];
                if !tab.attach_viewer(&self.panes, tab.focus, pane) { return; }
                let key = tab.key;
                let moved = self.tabs.remove(self.active);
                self.mru.remove(moved.key);
                self.active = index - usize::from(self.active < index);
                self.mru.visit(key);
                self.dirty = true;
                return;
            }
        }
        if self.split_git_view(pane) { return; }
        if let Some(view) = self.file_viewers.get(&pane) {
            let (source, document, line) = (view.source.clone(), view.document.clone(), view.top + 1);
            let id = self.open_view(source.name().to_owned(), "", Some(pane));
            self.install_file_view(id, source, document, Some(line));
            return;
        }
        self.open_buffer_view(Some(pane));
    }

    pub(crate) fn open_buffer_in_tab(&mut self) { self.open_buffer_view(None); }

    fn open_buffer_view(&mut self, split: Option<PaneId>) {
        let Some(pane) = self.focused_pane() else { return };
        let Some(text) = self.terminal(pane).map(|terminal| terminal.lock().buffer_text()) else { return };
        let title = self.panes.get(&pane).map(|p| p.name.clone().or_else(|| p.title.clone()).unwrap_or_else(|| p.profile.name.clone())).unwrap_or_default();
        self.open_view(tf("Buffer of {title}", &[("title", &title)]), &text, split);
    }

    pub(crate) fn open_viewer_tab(&mut self, title: String, text: &str) -> PaneId { self.open_view(title, text, None) }

    pub(crate) fn new_viewer(&mut self, title: String, text: &str) -> PaneId {
        let profile = Profile { id: "viewer".into(), name: title.clone(), private: true, viewer: true, hold: true, ..Profile::default() };
        let id = self.new_pane_in(profile, None);
        if let Some(pane) = self.panes.get_mut(&id) {
            pane.pending = None;
            pane.exited = Some(None);
            pane.title = Some(title);
            let normalized = viewer_text(text);
            let mut terminal = pane.terminal.lock();
            terminal.feed(normalized.as_bytes());
            pane.activity_seq = terminal.output_seq();
        }
        id
    }

    pub(crate) fn open_view(&mut self, title: String, text: &str, split: Option<PaneId>) -> PaneId {
        let id = self.new_viewer(title, text);
        if let Some(source) = split.filter(|id| !self.multiplexers.routes.contains_key(id)) {
            if self.tabs.iter_mut().find(|t| t.root.contains(source)).is_some_and(|tab| tab.attach_viewer(&self.panes, source, id)) {
                self.dirty = true;
                return id;
            }
        }
        self.cancel_tab_interactions();
        self.hide_floating();
        let tab = Tab::new(Node::Leaf(id), id);
        let at = self.tab_insert_index(false);
        self.tabs.insert(at, tab);
        self.active = at;
        self.mru.visit(self.tabs[at].key);
        self.dirty = true;
        id
    }

    pub(crate) fn open_private_tab(&mut self) {
        let Some(mut profile) = self.default_profile() else { return };
        profile.private = true;
        self.open_tab(profile);
    }

    fn refresh_history_overlay(&mut self, pane: PaneId, seq: u64, id: &str, marked: bool) {
        let Some(o) = self.overlay.as_ref().filter(|o| o.kind == crate::overlay::OverlayKind::CommandHistory(pane)) else { return };
        let value = o.selected_value();
        let rebuild = (seq != o.history_seq).then(|| self.command_history_picks(pane));
        let o = self.overlay.as_mut().unwrap();
        if let Some((seq, items)) = rebuild {
            o.history_seq = seq;
            o.replace_results(items);
        } else if let Some(item) = o.items.iter_mut().find(|item| item.value == id) {
            if marked { item.label.insert_str(0, "★ "); }
            else if item.label.starts_with("★ ") { item.label.drain(.."★ ".len()); }
            o.refresh_filter();
        }
        if let Some(position) = value.and_then(|value| o.shown.iter().position(|(index, _)| o.items[*index].value == value)) {
            o.selected = position;
        }
    }

    pub(crate) fn output_notice(&mut self, message: &str) {
        self.tab_toast = Some(Toast::new(message.to_owned(), self.clock(), TOAST, false));
        self.dirty = true;
    }
}

#[cfg(test)]
#[path = "../test/output_views.rs"]
mod tests;
