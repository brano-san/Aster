use crate::app::{App, Effect, Tab, TOAST};
use crate::i18n::{t, tf};
use crate::notices::Toast;
use crate::panes::{Node, PaneId};
use crate::profile::Profile;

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

pub(crate) fn next_bookmark(bookmarks: &[u64], current: Option<u64>, older: bool) -> Option<u64> {
    let first = *bookmarks.first()?;
    let last = *bookmarks.last()?;
    Some(match (current, older) {
        (None, true) => last,
        (None, false) => first,
        (Some(at), true) => bookmarks.iter().rev().copied().find(|&id| id < at).unwrap_or(last),
        (Some(at), false) => bookmarks.iter().copied().find(|&id| id > at).unwrap_or(first),
    })
}

#[derive(Default)]
pub(crate) struct Bookmarks {
    pub(crate) ids: std::collections::BTreeSet<u64>,
    current: Option<u64>,
}

impl App {
    fn history_ids(&self, pane: PaneId) -> Vec<u64> {
        self.terminal(pane).map_or_else(Vec::new, |terminal| terminal.lock().command_history().into_iter().map(|entry| entry.id).collect())
    }

    fn prune_bookmarks(&mut self, pane: PaneId) {
        let ids = self.history_ids(pane);
        if let Some(marks) = self.command_bookmarks.get_mut(&pane) {
            marks.ids.retain(|id| ids.contains(id));
            if marks.current.is_some_and(|id| !marks.ids.contains(&id)) {
                marks.current = None;
            }
        }
    }

    pub(crate) fn is_bookmarked(&self, pane: PaneId, id: u64) -> bool {
        self.command_bookmarks.get(&pane).is_some_and(|marks| marks.ids.contains(&id))
    }

    pub(crate) fn toggle_command_bookmark(&mut self, pane: PaneId, value: &str) {
        let Some(id) = value.parse::<u64>().ok() else { return };
        self.prune_bookmarks(pane);
        if !self.history_ids(pane).contains(&id) {
            return self.output_notice(t("This command is no longer in the buffer"));
        }
        let marks = self.command_bookmarks.entry(pane).or_default();
        if !marks.ids.remove(&id) {
            marks.ids.insert(id);
        }
        self.refresh_history_overlay(pane);
        self.dirty = true;
    }

    pub(crate) fn jump_bookmark(&mut self, older: bool) {
        let Some(pane) = self.focused_pane() else { return };
        self.prune_bookmarks(pane);
        let Some(marks) = self.command_bookmarks.get(&pane).filter(|marks| !marks.ids.is_empty()) else {
            return self.output_notice(t("No bookmarked commands in this pane"));
        };
        let ids: Vec<u64> = marks.ids.iter().copied().collect();
        let Some(target) = next_bookmark(&ids, marks.current, older) else { return };
        if self.reveal_command_output(pane, target) {
            if let Some(marks) = self.command_bookmarks.get_mut(&pane) {
                marks.current = Some(target);
            }
            self.dirty = true;
        }
    }

    pub(crate) fn export_command_markdown(&mut self, pane: PaneId, value: &str) {
        let Some(id) = value.parse::<u64>().ok() else { return };
        let Some(terminal) = self.terminal(pane) else { return };
        let (entry, output) = {
            let terminal = terminal.lock();
            (terminal.command_history().into_iter().find(|entry| entry.id == id), terminal.command_output(id))
        };
        let (Some(entry), Some(output)) = (entry, output) else {
            return self.output_notice(t("This command is no longer in the buffer"));
        };
        self.overlay = None;
        self.push(Effect::OpenText { name: format!("command-{id}.md"), text: command_markdown(&self.redact_output(entry.command), entry.status, &self.redact_output(output)) });
        self.dirty = true;
    }

    pub(crate) fn open_command_in_tab(&mut self, pane: PaneId, value: &str) { self.open_command_view(pane, value, false); }

    pub(crate) fn open_command_view(&mut self, pane: PaneId, value: &str, split: bool) {
        let Some(id) = value.parse::<u64>().ok() else { return };
        let Some(terminal) = self.terminal(pane) else { return };
        let (entry, output) = {
            let terminal = terminal.lock();
            (terminal.command_history().into_iter().find(|entry| entry.id == id), terminal.command_output(id))
        };
        let (Some(entry), Some(output)) = (entry, output) else {
            return self.output_notice(t("This command is no longer in the buffer"));
        };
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
            let target = self.tabs.iter().enumerate().filter(|(i, tab)| *i != self.active && self.panes.contains_key(&tab.focus) && !self.multiplexers.routes.contains_key(&tab.focus))
                .min_by_key(|(_, tab)| self.mru.rank(tab.key)).map(|(_, tab)| tab.key);
            if let Some(key) = target {
                let moved = self.tabs.remove(self.active);
                self.mru.remove(moved.key);
                self.active = self.tabs.iter().position(|tab| tab.key == key).unwrap();
                let tab = &mut self.tabs[self.active];
                tab.root.split(tab.focus, crate::panes::Side::Right, pane);
                tab.zoomed = None;
                tab.focus = pane;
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
            let normalized = text.trim_end_matches(['\r', '\n']).replace("\r\n", "\n").replace('\n', "\r\n");
            let mut terminal = pane.terminal.lock();
            terminal.feed(normalized.as_bytes());
        }
        id
    }

    pub(crate) fn open_view(&mut self, title: String, text: &str, split: Option<PaneId>) -> PaneId {
        let id = self.new_viewer(title, text);
        if let Some(source) = split.filter(|id| !self.multiplexers.routes.contains_key(id)) {
            if let Some(tab) = self.tabs.iter_mut().find(|t| t.root.contains(source)) {
                tab.root.split(source, crate::panes::Side::Right, id);
                tab.focus = id;
                tab.zoomed = None;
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

    fn refresh_history_overlay(&mut self, pane: PaneId) {
        let items = self.command_history_picks(pane);
        let Some(o) = self.overlay.as_mut().filter(|o| o.kind == crate::overlay::OverlayKind::CommandHistory(pane)) else { return };
        let value = o.selected_value();
        o.replace_results(items);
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
