use crate::app::App;
use crate::i18n::t;
use crate::keymap::{Action, format_binding};
use crate::menu::Entry;
use crate::overlay::{CommandSection, Pick};

fn menu_path(parents: &[&str], label: &str, translate: fn(&str) -> &str) -> String {
    let mut path = String::new();
    for part in parents.iter().copied().chain([label]).map(translate) {
        if !path.is_empty() { path.push_str(" > "); }
        path.push_str(part);
    }
    path
}

impl App {
    fn command_pick(&self, action: &Action, label: String, source_label: String) -> Pick {
        let hint = self.keymap.bindings_of(action).next().map(format_binding).unwrap_or_default();
        Pick { label, source_label, hint, value: action.id(), ..Pick::default() }
    }

    fn dynamic_picks(&self) -> impl Iterator<Item = Pick> + '_ {
        self.dynamic_actions().into_iter().map(|entry| {
            let name = entry.name.as_deref();
            let mut pick = self.command_pick(&entry.action, entry.action.label_for(name), entry.action.source_label_for(name));
            pick.section = CommandSection::Dynamic;
            pick
        }).filter(|p| !self.config.palette.hidden_commands.contains(&p.value))
    }

    pub(crate) fn refresh_dynamic_commands(&mut self) {
        if !self.overlay.as_ref().is_some_and(|o| o.kind == crate::overlay::OverlayKind::Commands) { return; }
        let rows = self.dynamic_picks().collect();
        self.dirty |= self.overlay.as_mut().unwrap().replace_commands(CommandSection::Dynamic, rows);
    }

    pub(crate) fn command_picks(&self) -> Vec<Pick> {
        let mut picks: Vec<_> = Action::all()
            .filter(|a| !matches!(a, Action::InstallShellIntegration | Action::RemoveShellIntegration) || self.remote_hook_pane().is_some())
            .filter(|a| !matches!(a, Action::FindFile | Action::GitDiff) || self.finder_pane().is_some())
            .filter(|a| *a != Action::CommandSelector)
            .filter(|a| *a != Action::SessionInfo || self.session_info_pane().is_some())
            .filter(|a| *a != Action::ShowCrashReport || self.crash.report.is_some())
            .filter(|a| *a != Action::SerialSpeed || self.serial_pane().is_some())
            .filter(|a| *a != Action::SerialBreak || self.live_serial_pane().is_some())
            .filter(|a| *a != Action::SaveLayout || self.can_save_layout())
            .filter(|a| *a != Action::SaveAsProfile || self.focused_pane().is_some_and(|id| self.panes.contains_key(&id)))
            .filter(|a| *a != Action::SaveSelectionAsSnippet || self.focused_terminal().is_some_and(|t| t.lock().has_selection()))
            .filter(|a| *a != Action::CommandHistory || self.focused_terminal().is_some())
            .filter(|a| *a != Action::RerunTask || self.focused_pane().is_some_and(|pane| self.can_rerun_task(pane)))
            .filter(|a| !matches!(a, Action::DefaultTerminal(enable) if !self.default_terminal.offers(*enable)))
            .map(|action| Pick { section: CommandSection::Static, ..self.command_pick(&action, action.label(), action.source_label()) })
            .collect();

        picks.extend(self.dynamic_picks());
        for (parent, entries) in [("Tab", self.tab_menu_entries(self.active)), ("Terminal", self.terminal_menu_entries())] {
            picks.extend(entries.into_iter().filter_map(|entry| {
                let Entry::Item { label: std::borrow::Cow::Borrowed(label), action, .. } = entry else { return None };
                Some(self.command_pick(&action, menu_path(&[parent], label, t), menu_path(&[parent], label, |name| name)))
            }));
        }
        if cfg!(windows) {
            picks.extend(crate::settings::TRAY_MENU.iter().map(|(label, action)| {
                self.command_pick(action, menu_path(&["Aster"], label, t), menu_path(&["Aster"], label, |name| name))
            }));
        }
        picks.extend(self.tab_picks());
        picks.extend(self.closed_tab_picks());
        picks.extend(self.snippet_picks());
        picks.extend(self.macro_picks());
        picks.extend(self.snapshot_picks());
        picks.retain(|pick| pick.section == CommandSection::Dynamic || !self.config.palette.hidden_commands.contains(&pick.value));
        picks
    }
}

#[cfg(test)]
#[path = "../test/palette.rs"]
mod tests;
