use crate::app::App;
use crate::panes::PaneId;

impl App {
    pub(crate) fn finish_session_services(&mut self, pane: PaneId, code: Option<u32>) {
        if let Some(state) = self.panes.get(&pane) {
            self.ssh_status_ended(pane, crate::ssh_status::exit_reason(code), state.reconnect_at);
        }
        self.end_file_transfers(pane);
    }
}
