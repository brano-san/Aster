use crate::app::App;
use crate::i18n::tf;
use std::fmt::Write;

impl App {
    pub(crate) fn inspector_text(&self) -> Option<String> {
        let pane_id = self.focused_pane()?;
        let pane = self.panes.get(&pane_id)?;
        let terminal = pane.terminal.lock();
        let size = terminal.size();
        let cursor = terminal.cursor();
        let mut out = String::new();
        let mut line = |name: &str, value: String| {
            let _ = writeln!(out, "{name:<22} {value}");
        };
        line("profile", format!("{} ({})", pane.profile.name, pane.profile.id));
        line("command", std::iter::once(pane.profile.command.as_str()).chain(pane.profile.args.iter().map(String::as_str)).collect::<Vec<_>>().join(" "));
        line("process", pane.pid.map_or_else(|| "none".to_owned(), |pid| pid.to_string()));
        line("persistent host", pane.host_id.map_or_else(|| "no".to_owned(), |id| format!("session {id}")));
        line("state", match pane.exited { Some(Some(code)) => format!("exited with code {code}"), Some(None) => "exited".to_owned(), None => "running".to_owned() });
        line("grid", format!("{} × {}", size.cols, size.rows));
        line("cursor", format!("line {}, column {}, {:?}{}", cursor.line, cursor.col, cursor.shape, if cursor.wide { ", wide" } else { "" }));
        line("scrollback", format!("{} lines kept, {} above the screen, limit {}", terminal.history(), terminal.display_offset(), self.config.terminal.scrollback_lines));
        line("title", pane.title.as_deref().or(terminal.title()).unwrap_or("none").to_owned());
        line("folder", terminal.reported_cwd().map_or_else(|| terminal.cwd().map_or_else(|| "unknown".to_owned(), |cwd| format!("{cwd} (not reported by the shell)")), str::to_owned));
        line("shell integration", if terminal.shell_integrated() { format!("on, {} commands", terminal.command_history().len()) } else { "off".to_owned() });
        line("command running", terminal.shell_command_running().to_string());
        line("progress", terminal.progress().map_or_else(|| "none".to_owned(), |p| format!("{:?} {}%", p.state, p.percent)));
        line("output sequence", terminal.output_seq().to_string());
        line("modes", format!("{:?}", terminal.mode()));
        line("git", self.pane_git(pane_id).map_or_else(|| "not a repository or not checked".to_owned(), crate::git_status::GitInfo::label));
        line("font", format!("{} {} px", self.config.terminal.font, self.config.terminal.font_size));
        Some(out)
    }

    pub(crate) fn open_inspector(&mut self) {
        let Some(text) = self.inspector_text() else { return };
        let title = self.focused_pane().and_then(|id| self.panes.get(&id)).map(|p| p.title.clone().unwrap_or_else(|| p.profile.name.clone())).unwrap_or_default();
        self.open_viewer_tab(tf("Inspector: {title}", &[("title", &title)]), &text);
    }
}

#[cfg(test)]
#[path = "../test/inspector.rs"]
mod tests;
