use crate::app::{App, Effect};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(crate) struct Status {
    seq: u64,
    prompt: u64,
    due: Option<Instant>,
    long_prompt: Option<u64>,
    pub needs_input: bool,
    probe: Option<(u64, u32)>,
    next_probe: Option<Instant>,
    pub program: Option<String>,
}

fn question(line: &str) -> bool {
    let s = line.trim_end();
    s.ends_with(['?', ':']) || s.to_ascii_lowercase().ends_with("[y/n]") || s.to_ascii_lowercase().ends_with("(yes/no)")
}

impl Status {
    pub fn clear_focus(&mut self) {
        self.needs_input = false;
        self.due = None;
        self.long_prompt = None;
    }

    pub fn long_finished(&mut self) { self.long_prompt = Some(self.prompt); }

    fn observe(&mut self, now: Instant, terminal: &aster_vt::Terminal, focused: bool, background: bool) {
        let seq = terminal.output_seq();
        let prompt = terminal.prompt_serial();
        if focused {
            self.clear_focus();
        } else {
            if self.seq != seq {
                self.due = Some(now + Duration::from_secs(3));
            }
            if self.long_prompt.is_some_and(|start| start != prompt) {
                self.needs_input |= background;
                self.long_prompt = None;
            }
            if self.due.is_some_and(|time| now >= time) {
                self.due = None;
                self.needs_input |= question(&terminal.prompt_line().0);
            }
        }
        self.seq = seq;
        self.prompt = prompt;
    }
}

impl App {
    pub(crate) fn update_pane_status(&mut self, now: Instant) {
        let focus = self.focused.then(|| self.focused_pane()).flatten();
        let active = self.tabs.get(self.active).map(|t| t.root.panes()).unwrap_or_default();
        for (&id, pane) in &mut self.panes {
            if pane.profile.viewer || pane.exited.is_some() {
                pane.status = Status::default();
                continue;
            }
            let previous = pane.status.needs_input;
            pane.status.observe(now, &pane.terminal.lock(), Some(id) == focus, !self.focused || !active.contains(&id));
            self.dirty |= previous != pane.status.needs_input;
        }
    }

    pub(crate) fn tab_needs_input(&self, index: usize) -> bool {
        self.tabs.get(index).is_some_and(|t| t.root.panes().iter().any(|id| self.panes.get(id).is_some_and(|p| p.status.needs_input)))
    }

    pub(crate) fn pane_status_deadline(&self, now: Instant) -> Option<Instant> {
        let needs_input = self.panes.values().filter_map(|p| p.status.due).min();
        let programs = self.tabs.iter().filter(|_| self.focused).filter_map(|t| self.panes.get(&t.focus))
            .filter(|p| p.exited.is_none() && p.profile.is_local() && !p.profile.viewer && p.pid.is_some_and(|pid| pid != 0) && p.status.probe.is_none())
            .map(|p| p.status.next_probe.unwrap_or(now)).min();
        needs_input.into_iter().chain(programs).min()
    }

    pub(crate) fn poll_foreground_programs(&mut self, now: Instant) {
        if !self.focused { return; }
        for tab in &self.tabs {
            let Some(p) = self.panes.get_mut(&tab.focus) else { continue };
            let Some(pid) = p.pid.filter(|&pid| pid != 0 && p.exited.is_none() && p.profile.is_local() && !p.profile.viewer) else { continue };
            if p.status.probe.is_some() || p.status.next_probe.is_some_and(|due| now < due) { continue; }
            let request = crate::close::command_probe_id();
            p.status.probe = Some((request, pid));
            p.status.next_probe = Some(now + Duration::from_secs(2));
            self.effects.push(Effect::ForegroundChild { request, pid });
        }
    }

    pub(crate) fn program_probe_ready(&mut self, request: u64, pid: u32, child: Option<&(u32, String)>) {
        let Some(p) = self.panes.values_mut().find(|p| p.status.probe == Some((request, pid))) else { return };
        p.status.probe = None;
        let name = child.filter(|_| p.pid == Some(pid) && p.exited.is_none()).map(|(_, name)| name.clone());
        self.dirty |= p.status.program != name;
        p.status.program = name;
        self.schedule_timer();
    }
}

#[cfg(test)]
#[path = "../test/pane_status.rs"]
mod tests;
