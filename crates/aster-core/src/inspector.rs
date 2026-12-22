use crate::app::{App, Effect};
use crate::i18n::{t, tf};
use crate::panes::PaneId;
use aster_gfx::render::Rect;
use std::time::{Duration, Instant};
use std::fmt::Write;

const INTERVAL: Duration = Duration::from_millis(500);

pub(crate) struct Inspector {
    pub source: PaneId,
    seq: u64,
    due: Instant,
}

impl App {
    pub(crate) fn inspector_text(&self, pane_id: PaneId) -> Option<String> {
        let pane = self.panes.get(&pane_id)?;
        let terminal = pane.terminal.lock();
        let size = terminal.size();
        let cursor = terminal.cursor();
        let mut out = String::new();
        let mut line = |name: &str, mut value: String| {
            value = terminal.diagnostic_text(&value);
            value.retain(|c| !c.is_control());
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
        line("shell integration", if terminal.shell_integrated() { format!("on, {} commands", terminal.command_history_len()) } else { "off".to_owned() });
        line("command running", terminal.shell_command_running().to_string());
        line("progress", terminal.progress().map_or_else(|| "none".to_owned(), |p| format!("{:?} {}%", p.state, p.percent)));
        line("output sequence", terminal.output_seq().to_string());
        line("modes", format!("{:?}", terminal.mode()));
        line("git", self.pane_git(pane_id).map_or_else(|| "not a repository or not checked".to_owned(), crate::git_status::GitInfo::label));
        line("font", format!("{} {} px", self.config.terminal.font, self.config.terminal.font_size));
        let _ = writeln!(out, "\n{}", t("Recent terminal events"));
        for event in terminal.inspection_log() { let _ = writeln!(out, "{event}"); }
        Some(out)
    }

    pub(crate) fn open_inspector(&mut self) {
        let Some(source) = self.focused_pane() else { return };
        if self.inspectors.contains_key(&source) { return; }
        if let Some(viewer) = self.inspectors.iter().find_map(|(&viewer, info)| (info.source == source).then_some(viewer)) {
            self.activate_workspace_for_pane(viewer);
            if let Some(index) = self.tabs.iter().position(|tab| tab.root.contains(viewer)) { self.activate(index); self.focus_pane(viewer); }
            return;
        }
        let Some(pane) = self.panes.get(&source) else { return };
        let title = pane.title.clone().unwrap_or_else(|| pane.profile.name.clone());
        let seq = {
            let mut terminal = pane.terminal.lock();
            terminal.inspect(true);
            terminal.seq()
        };
        let Some(text) = self.inspector_text(source) else { return };
        let viewer = self.open_viewer_tab(tf("Inspector: {title}", &[("title", &title)]), &text);
        self.inspectors.insert(viewer, Inspector { source, seq, due: self.clock() + INTERVAL });
        self.schedule_timer();
    }

    pub(crate) fn inspector_deadline(&self) -> Option<Instant> {
        self.inspectors.values().map(|view| view.due).min()
    }

    pub(crate) fn refresh_inspectors(&mut self, now: Instant) {
        let due: Vec<_> = self.inspectors.iter_mut().filter(|(_, view)| now >= view.due).map(|(&id, view)| {
            view.due = now + INTERVAL;
            (id, view.source, view.seq)
        }).collect();
        for (viewer, source, previous) in due {
            let Some(seq) = self.terminal(source).map(|t| t.lock().seq()) else { continue };
            if seq == previous { continue; }
            let Some(text) = self.inspector_text(source) else { continue };
            if let Some(terminal) = self.terminal(viewer) {
                let mut terminal = terminal.lock();
                let offset = terminal.display_offset() as i32;
                terminal.scroll(aster_vt::Scroll::Bottom);
                let body = text.trim_end().replace('\n', "\r\n");
                terminal.feed(format!("\x1b[3J\x1b[2J\x1b[H{body}").as_bytes());
                if offset > 0 { terminal.scroll(aster_vt::Scroll::Delta(offset)); }
                drop(terminal);
                self.inspectors.get_mut(&viewer).expect("live inspector").seq = seq;
                self.dirty = true;
            }
        }
    }

    pub(crate) fn release_inspector(&mut self, pane: PaneId) {
        if let Some(view) = self.inspectors.remove(&pane) {
            if let Some(terminal) = self.terminal(view.source) { terminal.lock().inspect(false); }
            if let Some(terminal) = self.terminal(pane) {
                terminal.lock().feed(format!("\r\n\r\n{}", t("Inspection ended. The text above is the last captured state.")).as_bytes());
                self.dirty = true;
            }
        }
        if let Some(viewer) = self.inspectors.iter().find_map(|(&viewer, view)| (view.source == pane).then_some(viewer)) {
            self.release_inspector(viewer);
        }
    }

    pub(crate) fn inspector_buttons(&self, pane: PaneId, rect: Rect) -> Option<[Rect; 2]> {
        self.inspectors.get(&pane)?;
        let s = self.ui();
        let header = self.pane_header(pane, rect);
        let width = (139.0 * s).min((header.w - 8.0 * s) / 2.0);
        if width < 46.0 * s { return None; }
        let end = header.right() - 3.0 * s;
        Some([end - width * 2.0 - 4.0 * s, end - width].map(|x| Rect::new(x, header.y + 2.0 * s, width, header.h - 4.0 * s)))
    }

    pub(crate) fn inspector_recording(&self, pane: PaneId) -> bool {
        self.inspectors.get(&pane).and_then(|view| self.terminal(view.source)).is_some_and(|t| t.lock().inspecting_recording())
    }

    pub(crate) fn inspector_action(&mut self, viewer: PaneId, export: bool) {
        let Some(source) = self.inspectors.get(&viewer).map(|v| v.source) else { return };
        if export { self.push(Effect::ExportInspection { source, viewer }); }
        else if let Some(terminal) = self.terminal(source) { terminal.lock().toggle_inspection_recording(); }
        self.dirty = true;
    }

    pub(crate) fn mask_inspection_input(&self, pane: PaneId, secret: bool) {
        if !self.inspectors.values().any(|view| view.source == pane) { return; }
        if let Some(terminal) = self.terminal(pane) {
            let mut terminal = terminal.lock();
            if terminal.inspecting_recording() && (secret || aster_proto::prompt::is_password_prompt(&terminal.prompt_line().0)) {
                terminal.inspection_secret_input();
            }
        }
    }
}

#[cfg(test)]
#[path = "../test/inspector.rs"]
mod tests;
