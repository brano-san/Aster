use crate::app::App;
use crate::i18n::t;
use crate::keymap::{Action, Binding, format_binding};
use crate::menu::Entry;
use crate::overlay::Pick;
use std::collections::HashMap;

fn menu_path(parents: &[&str], label: &str, translate: fn(&str) -> &str) -> String {
    let mut path = String::new();
    for part in parents.iter().copied().chain([label]).map(translate) {
        if !path.is_empty() { path.push_str(" > "); }
        path.push_str(part);
    }
    path
}

impl App {
    fn command_pick(hints: &HashMap<&Action, &Binding>, action: &Action, label: String, source_label: String) -> Pick {
        let hint = hints.get(action).map(|binding| format_binding(binding)).unwrap_or_default();
        Pick { label, source_label, hint, value: action.id(), ..Pick::default() }
    }

    pub(crate) fn command_picks(&self) -> Vec<Pick> {
        let hints = self.keymap.first_bindings();
        let mut picks: Vec<_> = Action::all()
            .filter(|a| !matches!(a, Action::InstallShellIntegration | Action::RemoveShellIntegration) || self.remote_hook_pane().is_some())
            .filter(|a| !matches!(a, Action::FindFile | Action::GitDiff) || self.finder_pane().is_some())
            .filter(|a| *a != Action::SessionInfo || self.session_info_pane().is_some())
            .filter(|a| *a != Action::ShowCrashReport || self.crash.report.is_some())
            .filter(|a| !matches!(a, Action::SerialSpeed | Action::SerialBreak) || self.serial_pane().is_some())
            .filter(|a| *a != Action::SaveLayout || self.can_save_layout())
            .filter(|a| *a != Action::SaveAsProfile || self.focused_pane().is_some_and(|id| self.panes.contains_key(&id)))
            .filter(|a| *a != Action::SaveSelectionAsSnippet || self.focused_terminal().is_some_and(|t| t.lock().has_selection()))
            .filter(|a| *a != Action::CommandHistory || self.focused_terminal().is_some())
            .filter(|a| *a != Action::RerunTask || self.focused_pane().is_some_and(|pane| self.can_rerun_task(pane)))
            .filter(|a| !matches!(a, Action::DefaultTerminal(enable) if !self.default_terminal.offers(*enable)))
            .map(|action| Self::command_pick(&hints, &action, action.label(), action.source_label()))
            .collect();

        picks.extend(self.dynamic_actions().into_iter().map(|entry| {
            let name = entry.name.as_deref();
            Self::command_pick(&hints, &entry.action, entry.action.label_for(name), entry.action.source_label_for(name))
        }));
        for (parent, entries) in [("Tab", self.tab_menu_entries(self.active)), ("Terminal", self.terminal_menu_entries())] {
            picks.extend(entries.into_iter().filter_map(|entry| {
                let Entry::Item { label: std::borrow::Cow::Borrowed(label), action, .. } = entry else { return None };
                Some(Self::command_pick(&hints, &action, menu_path(&[parent], label, t), menu_path(&[parent], label, |name| name)))
            }));
        }
        if cfg!(windows) {
            picks.extend(crate::settings::TRAY_MENU.iter().map(|(label, action)| {
                Self::command_pick(&hints, action, menu_path(&["Aster"], label, t), menu_path(&["Aster"], label, |name| name))
            }));
        }
        picks.extend(self.tab_picks());
        picks.extend(self.closed_tab_picks());
        picks.extend(self.snippet_picks());
        picks.extend(self.macro_picks());
        picks.extend(self.snapshot_picks());
        picks.retain(|pick| !self.config.palette.hidden_commands.contains(&pick.value));
        picks
    }
}

#[cfg(test)]
#[path = "../test/palette.rs"]
mod tests;
