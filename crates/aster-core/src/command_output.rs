use crate::app::{App, Effect, TOAST};
use crate::i18n::{t, tf};
use crate::notices::Toast;
use crate::overlay::{OverlayKind, Pick};
use crate::panes::PaneId;
use crate::keymap::Action;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct CommandTarget {
    pane: PaneId,
    generation: u64,
    id: u64,
}

pub(crate) fn duration(ms: u64) -> String {
    if ms < 1000 { return tf("{n} ms", &[("n", &ms.to_string())]); }
    let tenths = ms / 100 + u64::from(ms % 100 >= 50);
    let sec = tenths / 10;
    match sec {
        0..60 => tf("{n} s", &[("n", &format!("{}{}{}", sec, crate::i18n::decimal_separator(), tenths % 10))]),
        60..3600 => tf("{m} min {s} s", &[("m", &(sec / 60).to_string()), ("s", &(sec % 60).to_string())]),
        _ => tf("{h} h {m} min", &[("h", &(sec / 3600).to_string()), ("m", &(sec / 60 % 60).to_string())]),
    }
}

impl App {
    pub(crate) fn command_target_at(&self, x: f32, y: f32) -> Option<CommandTarget> {
        let (pane, rect) = self.pane_at(x, y)?;
        let inner = crate::view::pane_inner_with(self.pane_terminal_rect(pane, rect), self.ui(), &self.config.terminal);
        if !inner.contains(x, y) || self.rewind.is_some() || self.file_viewers.contains_key(&pane) || self.git_views.contains_key(&pane) { return None; }
        let (line, col, _) = self.cell_at(pane, rect, x, y);
        let state = self.panes.get(&pane)?;
        let vt = state.terminal.lock();
        let id = vt.command_block_at(vt.viewport_point(line, col))?;
        Some(CommandTarget { pane, generation: state.generation, id })
    }

    pub(crate) fn current_block_action(&mut self, action: Action) {
        let Some(pane) = self.focused_pane() else { return };
        let Some(state) = self.panes.get(&pane) else { return };
        let cursor = self.copy_mode.filter(|mode| mode.pane == pane)
            .map(|mode| aster_vt::Point::new(aster_vt::Line(mode.line), aster_vt::Column(mode.col)));
        let id = state.terminal.lock().marked_command_id(cursor);
        let Some(id) = id else { return self.command_output_notice(t("No command marks in this pane")) };
        self.command_target_action(CommandTarget { pane, generation: state.generation, id }, action);
    }

    pub(crate) fn command_target_action(&mut self, target: CommandTarget, action: Action) {
        let CommandTarget { pane, generation, id } = target;
        let Some(state) = self.panes.get(&pane).filter(|p| p.generation == generation && self.focused_pane() == Some(pane)) else { return };
        let terminal = state.terminal.clone();
        let mut vt = terminal.lock();
        if action == Action::SelectOutput {
            if vt.select_block_output(id) { self.dirty = true; } else { self.command_output_notice(t("No output")); }
            return;
        }
        let Some(command) = vt.command_block_text(id).map(str::to_owned) else {
            return self.command_output_notice(t("This command is no longer in the buffer"));
        };
        if action == Action::RunCommandAgain {
            if !vt.at_shell_prompt() || vt.private_input() || state.exited.is_some() || state.disconnected {
                return self.command_output_notice(t("Wait for a shell prompt to run the command again"));
            }
            drop(vt);
            if command.trim().is_empty() || command.chars().any(|c| c.is_control() && c != '\n') {
                return self.command_output_notice(t("Cannot rerun empty input or control characters"));
            }
            if command.contains('\n') {
                self.send_paste(pane, &command, 0, 0);
                self.write(pane, vec![b'\r']);
            } else {
                self.write(pane, format!("{command}\r").into_bytes());
            }
            return;
        }
        let text = if action == Action::CopyCommandText { command } else {
            let Some(output) = vt.command_block_output(id) else { return self.command_output_notice(t("This command is no longer in the buffer")) };
            if action == Action::CopyCommandAndOutput { format!("{command}\n{output}") } else { output }
        };
        drop(vt);
        if text.is_empty() { return self.command_output_notice(t("No output")); }
        let text = self.redact_output(text);
        if action == Action::SaveCommandOutput {
            self.push(Effect::ExportBuffer { pane, text, archive: Default::default(), patterns: self.secret_patterns.clone() });
        } else {
            self.push(Effect::SetClipboard(text));
        }
    }

    pub(crate) fn marked_command_action(&mut self, action: crate::keymap::Action) {
        let Some(pane) = self.focused_pane() else { return };
        let Some(terminal) = self.terminal(pane) else { return };
        let cursor = self.copy_mode.filter(|mode| mode.pane == pane)
            .map(|mode| aster_vt::Point::new(aster_vt::Line(mode.line), aster_vt::Column(mode.col)));
        if action == Action::CopyCommandText {
            let text = terminal.lock().marked_command_text(cursor);
            if let Some(text) = text {
                self.push(Effect::SetClipboard(self.redact_output(text)));
            }
        } else if terminal.lock().select_marked_command(cursor, action == Action::SelectOutput) {
            self.dirty = true;
        }
    }

    pub(crate) fn command_history_picks(&self, pane: PaneId) -> (u64, Vec<Pick>) {
        let Some(terminal) = self.terminal(pane) else { return (0, Vec::new()) };
        let terminal = terminal.lock();
        let seq = terminal.seq();
        let history = terminal.command_history();
        let timings: Vec<_> = history.iter().map(|entry| terminal.command_timing(entry.id).filter(|timing| timing.started != 0).cloned()).collect();
        drop(terminal);
        let items = history.into_iter().zip(timings).map(|(entry, timing)| {
            let number = entry.id.to_string();
            let label = if entry.command.trim().is_empty() {
                tf("Command {number}", &[("number", &number)])
            } else {
                entry.command.split_whitespace().collect::<Vec<_>>().join(" ")
            };
            let label = if self.is_bookmarked(pane, entry.id) { format!("★ {label}") } else { label };
            let preview = if entry.preview.is_empty() { t("No output").to_owned() } else { entry.preview };
            let hint = if let Some(code) = entry.status { format!("{} {code} · {preview}", t("Exit code")) } else { preview };
            let hint = if let Some(timing) = timing {
                let start = (self.local_hms)(timing.started).map(|[h, m, s]| format!("{h:02}:{m:02}:{s:02}"));
                let elapsed = duration(timing.duration_ms);
                [start.as_deref(), Some(elapsed.as_str()), timing.cwd.as_deref(), Some(&hint)].into_iter().flatten().collect::<Vec<_>>().join(" · ")
            } else { hint };
            Pick { label, hint, value: number, ..Pick::default() }
        }).collect();
        (seq, items)
    }

    pub(crate) fn search_command_output(&mut self, pane: PaneId, value: &str) {
        let Some(command) = value.parse::<u64>().ok() else { return };
        let available = self.focused_pane() == Some(pane) && self.reveal_command_output(pane, command);
        if available {
            self.open_output_search(OverlayKind::CommandOutput(pane, command));
        } else {
            self.command_output_notice(t("This command is no longer in the buffer"));
        }
    }

    pub(crate) fn copy_command_from_history(&mut self, pane: PaneId, value: &str) {
        let Some(command) = value.parse::<u64>().ok() else { return };
        if self.focused_pane() != Some(pane) { return }
        let output = self.terminal(pane).and_then(|terminal| terminal.lock().command_output(command));
        match output {
            Some(output) if !output.is_empty() => {
                self.overlay = None;
                self.push(Effect::SetClipboard(self.redact_output(output)));
                self.dirty = true;
            }
            Some(_) => self.command_output_notice(t("No output")),
            None => self.command_output_notice(t("This command is no longer in the buffer")),
        }
    }

    fn command_output_notice(&mut self, message: &str) {
        self.tab_toast = Some(Toast::new(message.to_owned(), self.clock(), TOAST, false));
        self.dirty = true;
    }
}
