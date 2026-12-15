use crate::app::App;
use aster_vt::{ProgramState, Progress};

#[cfg(test)]
thread_local! { pub(crate) static LOCKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

#[derive(Clone, Copy, Default)]
pub(crate) struct Indicators {
    pub activity: bool,
    pub needs_input: bool,
    pub state: Option<ProgramState>,
    pub progress: Option<Progress>,
}

impl App {
    pub(crate) fn tab_frame(&mut self, index: usize) -> Indicators {
        let Some(tab) = self.tabs.get(index) else { return Indicators::default() };
        let mut frame = Indicators {
            activity: tab.command_watch == crate::close::CommandWatch::Finished,
            progress: self.transfer_progress(index),
            ..Default::default()
        };
        let mut focused = None;
        let mut first = None;
        let panes = &mut self.panes;
        tab.root.any_pane(|id| {
            let Some(pane) = panes.get_mut(&id) else { return false };
            let state = pane.status.state;
            frame.needs_input |= pane.status.needs_input || state == Some(ProgramState::Waiting) || pane.notes.attention;
            frame.state = frame.state.into_iter().chain(state).min_by_key(|s| match s {
                ProgramState::Waiting => 0, ProgramState::Error => 1, ProgramState::Working => 2, ProgramState::Done => 3,
            });
            if pane.exited.is_some() { return false; }
            #[cfg(test)]
            LOCKS.with(|n| n.set(n.get() + 1));
            let terminal = pane.terminal.lock();
            let seq = terminal.output_seq();
            if pane.status.panel_seq.replace(Some(seq)) != Some(seq) || index == self.active && pane.seen != seq {
                self.workspace_index.get_mut().dirty = true;
            }
            if index == self.active { pane.seen = seq; } else { frame.activity |= pane.seen != seq; }
            if frame.progress.is_none() {
                if id == tab.focus { focused = terminal.progress(); }
                else if first.is_none() { first = terminal.progress(); }
            }
            false
        });
        frame.progress = frame.progress.or(focused).or(first);
        frame
    }
}
