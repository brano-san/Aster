use crate::app::{App, Pane, Tab};
use crate::panes::{Node, PaneId};
use std::collections::HashMap;
use std::time::{Duration, Instant};

const OUTPUT_WATCH_INTERVAL: Duration = Duration::from_secs(1);

fn output_sum(panes: &HashMap<PaneId, Pane>, ids: impl IntoIterator<Item = PaneId>) -> u64 {
    ids.into_iter().filter_map(|id| panes.get(&id)).map(|pane| pane.terminal.lock().output_seq()).fold(0, u64::wrapping_add)
}

impl Tab {
    pub(crate) fn include_output_tree(&mut self, panes: &HashMap<PaneId, Pane>, root: &Node) {
        if let Some(previous) = self.output_watch.as_mut() {
            *previous = previous.wrapping_add(output_sum(panes, root.panes()));
        }
    }

    pub(crate) fn exclude_output_panes(&mut self, panes: &HashMap<PaneId, Pane>, ids: impl IntoIterator<Item = PaneId>) {
        if let Some(previous) = self.output_watch.as_mut() {
            *previous = previous.wrapping_sub(output_sum(panes, ids));
        }
    }
}

impl App {
    pub(crate) fn can_watch_output(&self, index: usize) -> bool {
        self.tabs.get(index).is_some_and(|tab| tab.root.panes().iter().any(|id| self.panes.contains_key(id)))
    }

    pub(crate) fn toggle_output_watch(&mut self) {
        if !self.can_watch_output(self.active) {
            return;
        }
        let tab = &mut self.tabs[self.active];
        tab.output_watch = if tab.output_watch.is_some() { None } else { Some(output_sum(&self.panes, tab.root.panes())) };
        self.schedule_timer();
        self.dirty = true;
    }

    pub(crate) fn has_output_watch(&self) -> bool {
        self.all_tabs().any(|tab| tab.output_watch.is_some())
    }

    pub(crate) fn output_watch_deadline(&self, now: Instant) -> Option<Instant> {
        self.has_output_watch().then_some(now + OUTPUT_WATCH_INTERVAL)
    }

    pub(crate) fn forget_output_watch_pane(&mut self, pane: PaneId) {
        let mut tabs = self.tabs.iter_mut().chain(self.workspaces.iter_mut().flat_map(|workspace| &mut workspace.tabs));
        if let Some(tab) = tabs.find(|tab| tab.output_watch.is_some() && tab.root.contains(pane)) {
            tab.exclude_output_panes(&self.panes, [pane]);
        }
    }
}
