use crate::app::{App, SETTINGS_PANE};
use crate::keymap::Action;

impl App {
    pub(crate) fn applicable(&self, action: &Action) -> bool {
        use Action::*;
        let focus = self.focused_pane();
        let pane = focus.and_then(|id| self.panes.get(&id));
        let tab = self.tabs.get(self.active);
        let split = tab.is_some_and(|tab| matches!(tab.root, crate::panes::Node::Split { .. }));
        let routed = |id: Option<_>| id.is_some_and(|id| self.multiplexers.routes.contains_key(&id));
        let others = |keep: fn(usize, usize) -> bool| self.tabs.iter().enumerate().any(|(i, tab)| !tab.pinned && !keep(i, self.active));
        match action {
            InstallShellIntegration | RemoveShellIntegration => self.remote_hook_pane().is_some(),
            FindFile => self.finder_pane().is_some(),
            GitDiff => pane.is_some_and(|p| p.profile.is_local() && !p.profile.viewer && !p.profile.is_wsl()),
            SessionInfo => self.session_info_pane().is_some(),
            ConfigNotice => self.shown_config_notice().is_some(),
            ShowCrashReport => self.crash.report.is_some(),
            SerialSpeed => self.serial_pane().is_some(),
            SerialBreak => self.live_serial_pane().is_some(),
            SaveLayout => self.can_save_layout(),
            Copy | SaveSelectionAsSnippet => pane.is_some_and(|p| p.terminal.lock().has_selection()),
            RerunTask => focus.is_some_and(|id| self.can_rerun_task(id)),
            DefaultTerminal(enable) => self.default_terminal.offers(*enable),
            InstallForUser => self.installation == crate::installation::State::Available,
            ApplicationsMenu(install) => self.launcher_installed != Some(*install),
            OpenFiles => self.files.is_some() || focus.is_some_and(|id| self.can_browse(id)),
            ReconnectTab | DisconnectTab => pane.is_some_and(|p| !p.profile.is_local()),
            RestartTab => pane.is_some_and(|p| p.retry_launch.is_some() && !p.profile.viewer),
            RestartSsh => self.panes.values().any(|p| p.profile.ssh.is_some()),
            RestartSerial => self.panes.values().any(|p| p.profile.serial.is_some()),
            RestartTelnet => self.panes.values().any(|p| p.profile.is_telnet()),
            FillPassword => focus.is_some_and(|id| self.prompts.contains_key(&id)),
            InsertCorrection => pane.is_some_and(|p| p.correction.is_some()),
            StartLogging => focus.is_some_and(|id| self.session_log_job(id, true).is_some()),
            StopLogging => pane.is_some_and(|p| p.logging || p.log_override == Some(true)
                || p.log_override.is_none() && focus.is_some_and(|id| self.session_log_job(id, false).is_some())),
            InspectorRecord | InspectorExport => focus.is_some_and(|id| self.inspectors.contains_key(&id)),
            NotifyCommand => self.can_watch_command(self.active),
            NotifyOutput => self.can_watch_output(self.active),
            ClearRecentProfiles => !self.recent.is_empty(),
            UndoClose => !self.pending_closes.is_empty(),
            ReopenTab => !self.closed_tabs.is_empty() || !self.pending_closes.is_empty(),
            CloseOtherTabs => others(|i, active| i == active),
            CloseTabsToRight => others(|i, active| i <= active),
            CloseTabsToLeft => others(|i, active| i >= active),
            NextTab | PreviousTab | NextMruTab | PreviousMruTab | MoveTabLeft | MoveTabRight | ToggleLastTab => self.tabs.len() > 1,
            Tab(n) => self.tabs.is_empty() || usize::from(*n) <= self.tabs.len(),
            CombineTabs => self.tabs.iter().filter(|tab| tab.focus != SETTINGS_PANE).count() > 1 && !self.tabs.iter().any(|tab| routed(Some(tab.focus))),
            ExplodeTab | PaneToTab => split && !routed(tab.map(|tab| tab.focus)),
            RearrangePanes => self.rearranging() || split && !routed(focus),
            StackPanes | CycleLayout => split && !routed(focus),
            StackNext | StackPrevious => self.stack_step(1).is_some(),
            EqualizeSplits | PaneMaximize | PaneResizeLeft | PaneResizeRight | PaneResizeUp | PaneResizeDown => split,
            PaneNavUp | PaneNavDown | PaneNavLeft | PaneNavRight | PaneNavPrevious | PaneNavNext => split || self.visible_floating().is_some(),
            PaneNav(n) => self.visible_floating().is_some() || tab.is_some_and(|tab| usize::from(*n) <= tab.root.panes().len()),
            DuplicateTab => pane.is_some_and(|p| !p.profile.viewer),
            DuplicateAsAdmin => self.can_elevate() && pane.is_some_and(|p| !p.profile.viewer && p.profile.is_local()),
            NewAdminTab => self.can_elevate(),
            SaveAsProfile | ChangePaneProfile | CommandHistory | Clear | SelectAll | RewindScreen | QuickSelect | QuickOpen | CopyMode
                | PreviousPrompt | NextPrompt | CopyCommandOutput | SelectCommand | SelectOutput | CopyCommandText | CopyCommandAndOutput
                | SaveCommandOutput | RunCommandAgain | OpenOutputInSplit | OpenBufferTab | ExportBuffer | ToggleReadOnly | RenamePane | MovePaneToWindow
                | ScrollToTop | ScrollToBottom | ScrollPageUp | ScrollPageDown | ScrollUp | ScrollDown | NextHighlight | PreviousHighlight
                | NextBookmark | PreviousBookmark | ShowMatches | TerminalInspector | TypeSecret | CopyCurrentPath | DebugSaveState | DebugCopyState
                | DebugCopyOutput | DebugPasteOutput | DebugLoadOutput | DebugLoadState | DebugSaveOutput | DebugSaveFixture => pane.is_some(),
            _ => true,
        }
    }
}

#[cfg(test)]
#[path = "../test/applicable.rs"]
mod tests;
