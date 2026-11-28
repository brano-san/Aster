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
        if self.terminal(pane).is_some_and(|terminal| terminal.lock().reveal_command(target)) {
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
        self.push(Effect::OpenText { name: format!("command-{id}.md"), text: command_markdown(&entry.command, entry.status, &output) });
        self.dirty = true;
    }

    pub(crate) fn open_command_in_tab(&mut self, pane: PaneId, value: &str) {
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
        self.open_viewer_tab(title, &output);
    }

    pub(crate) fn open_buffer_in_tab(&mut self) {
        let Some(pane) = self.focused_pane() else { return };
        let Some(text) = self.terminal(pane).map(|terminal| terminal.lock().buffer_text()) else { return };
        let title = self.panes.get(&pane).map(|p| p.name.clone().or_else(|| p.title.clone()).unwrap_or_else(|| p.profile.name.clone())).unwrap_or_default();
        self.open_viewer_tab(tf("Buffer of {title}", &[("title", &title)]), &text);
    }

    pub(crate) fn open_viewer_tab(&mut self, title: String, text: &str) {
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
        let tab = Tab::new(Node::Leaf(id), id);
        let at = self.tab_insert_index(false);
        self.tabs.insert(at, tab);
        self.active = at;
        self.mru.visit(self.tabs[at].key);
        self.dirty = true;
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

    fn output_notice(&mut self, message: &str) {
        self.tab_toast = Some(Toast::new(message.to_owned(), self.clock(), TOAST, false));
        self.dirty = true;
    }
}

#[cfg(test)]
#[path = "../test/output_views.rs"]
mod tests;
