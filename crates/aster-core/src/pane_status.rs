use crate::app::{App, Effect};
use aster_vt::ProgramState;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(crate) struct Status {
    pub nested: Option<crate::nested_shell::Offer>,
    in_active_tab: bool,
    pub(crate) non_prompt: Option<(u64, u64)>,
    #[cfg(test)]
    prompt_reads: usize,
    seq: u64,
    pub(crate) panel_seq: std::cell::Cell<Option<u64>>,
    prompt: u64,
    due: Option<Instant>,
    long_prompt: Option<u64>,
    pub needs_input: bool,
    probe: Option<(u64, u32)>,
    next_probe: Option<Instant>,
    progress_due: Option<Instant>,
    pub program: Option<String>,
    pub state: Option<ProgramState>,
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
        self.state = terminal.program_state();
        if focused || !background || self.state.is_some() {
            self.clear_focus();
        } else {
            if self.seq != seq {
                self.due = Some(now + Duration::from_secs(3));
            }
            if self.long_prompt.is_some_and(|start| start != prompt) {
                self.needs_input = true;
                self.long_prompt = None;
            }
            if self.due.is_some_and(|time| now >= time) {
                self.due = None;
                self.needs_input |= question(&terminal.prompt_line().0);
            }
        }
        self.seq = seq;
        self.panel_seq.set(Some(seq));
        self.prompt = prompt;
    }
}

impl App {
    pub(crate) fn update_pane_status(&mut self, now: Instant) {
        self.poll_panes(now, false);
    }

    pub(crate) fn poll_panes(&mut self, now: Instant, scan_prompts: bool) {
        self.start_layout_commands(now);
        let focus = self.focused.then(|| self.focused_pane()).flatten();
        let mut observations = Vec::new();
        if scan_prompts && !self.config.terminal.sudo_passwords { self.prompts.clear(); }
        if let Some(tab) = self.tabs.get(self.active) {
            tab.root.any_pane(|id| {
                if let Some(pane) = self.panes.get_mut(&id) { pane.status.in_active_tab = true; }
                false
            });
        }
        for (&id, pane) in &mut self.panes {
            if Some(id) == focus && pane.notes.attention { pane.notes.attention = false; self.dirty = true; self.workspace_index.get_mut().dirty = true; }
            if pane.profile.viewer || pane.exited.is_some() {
                pane.status = Status::default();
                continue;
            }
            let seq = pane.status.panel_seq.get();
            let previous = (pane.status.needs_input, pane.status.state);
            let background = !std::mem::take(&mut pane.status.in_active_tab);
            let mut terminal = pane.terminal.lock();
            if scan_prompts {
                let key = (pane.generation, terminal.seq());
                if !self.config.terminal.sudo_passwords || pane.pending.is_some() {
                    pane.status.non_prompt = None;
                } else if pane.status.non_prompt != Some(key) {
                    #[cfg(test)]
                    { pane.status.prompt_reads += 1; }
                    let previous = self.prompts.get(&id);
                    let observation = crate::sudo::Observation::read(id, &terminal, previous);
                    if observation.asking || previous.is_some() {
                        pane.status.non_prompt = None;
                        observations.push(observation);
                    } else {
                        pane.status.non_prompt = Some(key);
                    }
                }
            }
            if let Some(offer) = &mut pane.status.nested {
                if !offer.active(&terminal, &self.config.terminal, pane.generation) {
                    pane.status.nested = None;
                    self.dirty = true;
                } else {
                    self.dirty |= offer.observe(now, terminal.output_seq());
                }
            }
            self.dirty |= terminal.expire_progress(now);
            pane.status.progress_due = terminal.progress_deadline();
            if Some(id) == focus { terminal.acknowledge_done(); }
            pane.status.observe(now, &terminal, Some(id) == focus, background);
            let changed = previous != (pane.status.needs_input, pane.status.state);
            self.dirty |= changed;
            self.workspace_index.get_mut().dirty |= changed || seq != pane.status.panel_seq.get();
        }
        self.apply_prompt_observations(observations);
    }


    pub(crate) fn pane_status_deadline(&self, now: Instant) -> Option<Instant> {
        let needs_input = self.panes.values().flat_map(|p| p.status.due.into_iter().chain(p.status.nested.as_ref().and_then(|o| o.due))).min();
        let programs = self.tabs.iter().filter(|_| self.focused).filter_map(|t| self.panes.get(&t.focus))
            .filter(|p| p.exited.is_none() && p.profile.is_local() && !p.profile.viewer && p.pid.is_some_and(|pid| pid != 0) && p.status.probe.is_none())
            .map(|p| p.status.next_probe.unwrap_or(now)).min();
        needs_input.into_iter().chain(programs).chain(self.panes.values().filter_map(|p| p.status.progress_due)).min()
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
            if self.tab_matchers.iter().any(crate::tab_rules::Matcher::uses_folder) || self.config.appearance.pane_titles || p.name.is_some() {
                self.folder_lookup(tab.focus);
            }
            self.effects.push(Effect::ForegroundChild { request, pid });
        }
    }

    pub(crate) fn program_probe_ready(&mut self, request: u64, pid: u32, child: Option<&(u32, String)>) {
        let Some(p) = self.panes.values_mut().find(|p| p.status.probe == Some((request, pid))) else { return };
        self.dirty |= p.apply_program(pid, child);
        self.schedule_timer();
    }

    pub fn foreground_children_ready(&mut self, answers: impl IntoIterator<Item = (u64, u32, Option<(u32, String)>)>) {
        let mut pending = std::collections::HashMap::new();
        for (request, pid, child) in answers {
            pending.entry((request, pid)).or_insert(child);
        }
        if pending.is_empty() { return; }
        let mut update = false;
        for pane in self.panes.values_mut() {
            let Some(key) = pane.status.probe else { continue };
            if let Some(child) = pending.remove(&key) {
                self.dirty |= pane.apply_program(key.1, child.as_ref());
                update = true;
            }
        }
        if let Some(key) = self.menu.as_ref().and_then(|menu| menu.process_request) {
            if let Some(child) = pending.remove(&key) {
                self.menu_probe_ready(key.0, key.1, child);
            }
        }
        if update { self.schedule_timer(); }
    }
}

impl crate::app::Pane {
    fn apply_program(&mut self, pid: u32, child: Option<&(u32, String)>) -> bool {
        self.status.probe = None;
        let name = child.filter(|_| self.pid == Some(pid) && self.exited.is_none()).map(|(_, name)| name);
        if self.status.program.as_ref() == name { return false; }
        self.status.program = name.cloned();
        true
    }
}

#[cfg(test)]
#[path = "../test/pane_status.rs"]
mod tests;
