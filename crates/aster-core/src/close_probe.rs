use crate::app::App;
use crate::close::{CloseConfirm, CloseTarget};
use crate::panes::PaneId;
use std::sync::mpsc::{self, Receiver, TryRecvError};

type Identity = (PaneId, u64, Option<u32>, bool);

pub(crate) struct Probe {
    target: CloseTarget,
    panes: Vec<Identity>,
    result: Receiver<Option<Vec<String>>>,
}

impl App {
    fn close_identities(&self, target: &CloseTarget) -> Vec<Identity> {
        self.target_panes(target).into_iter().filter_map(|id| {
            let pane = self.panes.get(&id)?;
            Some((id, pane.generation, pane.pid, pane.exited.is_some()))
        }).collect()
    }

    pub(crate) fn start_close_probe(&mut self, target: CloseTarget, mut pids: Vec<u32>) -> bool {
        let Some(probe) = self.children_probe.clone() else { return false };
        let panes = self.close_identities(&target);
        let mut known = std::collections::HashSet::new();
        pids.retain(|pid| known.insert(*pid));
        let wake = self.wake.clone();
        let (sender, result) = mpsc::sync_channel(1);
        let task = std::thread::Builder::new().name("aster-close-probe".into()).spawn(move || {
            let programs = probe(&pids).ok().map(|mut programs| {
                let mut seen = std::collections::HashSet::new();
                programs.retain(|name| seen.insert(name.clone()));
                programs
            });
            if sender.send(programs).is_ok() { wake(); }
        });
        if task.is_err() { return false; }
        self.close_probe = Some(Probe { target: target.clone(), panes, result });
        self.close_confirm = Some(CloseConfirm { target, programs: Vec::new(), ssh: false, button: 1, heading: Vec::new(), opened_at: self.clock() });
        self.overlay = None;
        self.menu = None;
        self.dirty = true;
        true
    }

    pub(crate) fn poll_close_probe(&mut self) {
        let Some(probe) = &self.close_probe else { return };
        let programs = match probe.result.try_recv() {
            Ok(programs) => programs,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => None,
        };
        self.complete_close_probe(programs);
    }

    fn complete_close_probe(&mut self, programs: Option<Vec<String>>) {
        let Some(probe) = self.close_probe.take() else { return };
        if self.close_confirm.as_ref().is_none_or(|c| c.target != probe.target) { return; }
        self.close_confirm = None;
        self.dirty = true;
        if self.close_identities(&probe.target) != probe.panes { return; }
        let programs = programs.unwrap_or_else(|| vec![crate::i18n::t("Could not check running programs").to_owned()]);
        self.confirm_programs(probe.target, programs);
        if self.close_confirm.is_some() { self.guard_replaced_prompt(crate::pointer::Owner::Close); }
    }

    #[cfg(test)]
    pub(crate) fn wait_close_probe(&mut self) {
        let programs = self.close_probe.as_ref().unwrap().result.recv().ok().flatten();
        self.complete_close_probe(programs);
    }
}
