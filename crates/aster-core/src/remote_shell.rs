use crate::app::{App, Effect, TOAST};
use crate::i18n::{t, tf};
use crate::input::{Key, Mods};
use crate::panes::PaneId;
use aster_proto::remote_shell::{Command, Report};

fn remote_error(error: aster_proto::remote_shell::Error) -> String {
    use aster_proto::remote_shell::Error;
    match error {
        Error::Unsupported => t("unsupported remote shell").into(),
        Error::MarksUnavailable => t("shell marks unavailable").into(),
        Error::Ambiguous => t("ambiguous shell integration markers").into(),
        Error::Incomplete => t("incomplete shell integration markers").into(),
        Error::Control => t("unexpected control character in shell integration block").into(),
        Error::Limit => t("remote output exceeds the size limit").into(),
        Error::Command => t("remote command failed").into(),
        Error::Timeout => t("remote command timed out").into(),
        Error::Exit(code, detail) => {
            let status = tf("Remote command exited with code {code}", &[("code",&code.to_string())]);
            if detail.is_empty() { status } else { format!("{status}: {detail}") }
        }
        Error::StartupChanged => t("The remote startup file has changed").into(),
        Error::Startup => t("unexpected remote startup file response").into(),
        Error::Expired => t("shell integration preview expired").into(),
        Error::Unavailable => t("remote operation unavailable").into(),
        Error::Encoding => t("Remote startup data is not UTF-8").into(),
        Error::Detail(message) => crate::i18n::ssh_error(&message),
        Error::Closed => t("the connection is closed").into(),
    }
}

impl App {
    pub fn active_ssh_marks(&self) -> Option<bool> {
        let pane = self.panes.get(&self.focused_pane()?)?;
        pane.profile.ssh.as_ref()?;
        Some(pane.terminal.lock().shell_integrated())
    }

    pub(crate) fn remote_hook_pane(&self) -> Option<PaneId> {
        self.focused_pane().filter(|id| self.ssh_forwards.contains_key(id) && self.panes.get(id).is_some_and(|p| p.exited.is_none() && p.profile.ssh.is_some()))
    }

    pub(crate) fn preview_remote_hook(&mut self, install: bool) {
        if let Some(pane) = self.remote_hook_pane() {
            self.push(Effect::RemoteShell { pane, command: Command::Preview { install } });
        }
    }

    pub(crate) fn remote_shell_report(&mut self, pane: PaneId, report: Report) {
        match report {
            Report::Preview { token, file, removed, added } => {
                let Some(host) = self.panes.get(&pane).and_then(|p| p.profile.ssh.as_deref()) else { return };
                let host: String = host.chars().filter(|c| !c.is_control()).collect();
                let title = tf("Changes to {file} on {host}", &[("file", &file), ("host", &host)]);
                let how = t("Press Ctrl+Enter to apply these changes or Esc to cancel.");
                let mut lines = vec![title.clone(), how.to_owned(), String::new()];
                lines.extend(removed.lines().map(|line| format!("- {line}")));
                lines.extend(added.lines().map(|line| format!("+ {line}")));
                lines.extend([String::new(), how.to_owned()]);
                let viewer = self.open_view(title, &lines.join("\n"), None);
                self.hook_previews.retain(|_, (source, _)| *source != pane);
                self.hook_previews.insert(viewer, (pane, token));
            }
            Report::SessionInfo(text) => self.show_session_info(pane, &text),
            Report::Applied => self.toast(t("Remote shell startup file updated").into(), TOAST),
            Report::Unchanged => self.toast(t("Shell integration is already in the requested state").into(), TOAST),
            Report::Error(error) => self.remote_shell_error(error),
        }
    }

    pub(crate) fn hook_preview_key(&mut self, key: Key, mods: Mods) -> bool {
        let Some(viewer) = self.focused_pane() else { return false };
        let Some(&(pane, token)) = self.hook_previews.get(&viewer) else { return false };
        let apply = key == Key::Enter && mods.ctrl && !mods.shift && !mods.alt && !mods.meta;
        if !apply && key != Key::Escape { return false; }
        if apply { self.push(Effect::RemoteShell { pane, command: Command::Apply(token) }); }
        self.close_pane(viewer);
        if self.panes.contains_key(&pane) { self.focus_pane(pane); }
        self.swallow_control = true;
        true
    }

    pub fn remote_shell_unavailable(&mut self) {
        self.remote_shell_error(aster_proto::remote_shell::Error::Closed);
    }

    fn remote_shell_error(&mut self, error: aster_proto::remote_shell::Error) {
        self.toast(tf("Remote shell: {error}", &[("error", &remote_error(error))]), TOAST);
    }
}

#[cfg(test)]
#[path = "../test/remote_shell.rs"]
mod tests;
