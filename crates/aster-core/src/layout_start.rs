use crate::app::{App, Effect, TOAST};
use crate::panes::{Node, PaneId, Side};
use crate::profile::Profile;
use crate::session::ProfileLayout;
use aster_proto::quote::{quote_path, shell_kind, ShellKind};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    #[serde(skip)]
    pub(crate) lookup: Option<crate::folders::Lookup>,
    #[serde(skip_serializing_if="Vec::is_empty")]
    pub commands: Vec<String>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub color: Option<String>,
    #[serde(skip_serializing_if="std::ops::Not::not")]
    pub focus: bool,
    #[serde(skip_serializing_if="BTreeMap::is_empty")]
    pub params: BTreeMap<String, String>,
    #[serde(skip_serializing_if="std::ops::Not::not")]
    pub worktree: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Request {
    pub profile: Profile,
    pub folder: Option<String>,
    pub split: Option<(Side, PaneId)>,
}

pub struct Worktree {
    request: Request,
    values: BTreeMap<String, String>,
    pub folder: String,
    pub branch: String,
}

impl Worktree {
    pub fn split_target(&self) -> Option<PaneId> { self.request.split.map(|(_, pane)| pane) }
}

const LOGIN_WAIT: Duration = Duration::from_secs(30);

impl crate::app::Pane {
    pub(crate) fn cancel_layout_commands(&mut self) {
        self.layout_commands.clear();
        self.layout_due = None;
    }

    pub(crate) fn layout_ready(&self) -> bool {
        !self.layout_commands.is_empty() && self.pending.is_none() && !self.ssh_connecting && self.exited.is_none()
            && self.reconnect_at.is_none() && !self.disconnected
    }

    fn login_running(&self) -> bool {
        self.login.as_ref().is_some_and(|done| !done.load(std::sync::atomic::Ordering::Acquire))
    }
}

impl Request {
    pub(crate) fn fields(&self) -> Vec<(String, String)> {
        let options = self.profile.layout.as_ref().unwrap().options();
        let mut fields = options.params.clone();
        if options.worktree {
            fields.entry("branch".into()).or_default();
            fields.entry("folder".into()).or_insert_with(|| self.folder.clone().unwrap_or_default());
        }
        fields.into_iter().collect()
    }
}

fn quoted_value(prefix: &str, value: &str, shell: ShellKind) -> String {
    let mut quote = None;
    let mut chars = prefix.chars();
    while let Some(c) = chars.next() {
        match (shell, c, quote) {
            (ShellKind::Unix, '\\', None | Some('"')) | (ShellKind::PowerShell, '`', None | Some('"')) | (ShellKind::Cmd, '^', None) => { chars.next(); }
            (_, _, Some(q)) if q == c => quote = None,
            (_, '"', None) | (ShellKind::Unix | ShellKind::PowerShell, '\'', None) => quote = Some(c),
            _ => {}
        }
    }
    match (shell, quote) {
        (ShellKind::Unix, Some('\'')) => value.replace('\'', r"'\''"),
        (ShellKind::PowerShell, Some('\'')) => value.replace('\'', "''"),
        (ShellKind::Unix, Some('"')) => value.replace('\\', "\\\\").replace('"', "\\\"").replace('$', "\\$").replace('`', "\\`"),
        (ShellKind::PowerShell, Some('"')) => value.replace('`', "``").replace('"', "`\"").replace('$', "`$"),
        (ShellKind::Cmd, Some('"')) => value.replace('"', "\"\""),
        _ => quote_path(value, shell),
    }
}

fn expand(source: &str, values: &BTreeMap<String, String>, shell: Option<ShellKind>) -> String {
    let mut result = String::new();
    let mut rest = source;
    while let Some(open) = rest.find('{') {
        result.push_str(&rest[..open]);
        rest = &rest[open+1..];
        if let Some((field, tail)) = rest.split_once('}') {
            let raw = field.strip_suffix(":raw");
            let Some(replacement) = values.get(raw.unwrap_or(field)) else { result.push('{'); continue };
            rest = tail;
            if let Some(kind) = shell.filter(|_| raw.is_none()) {
                if let Some(quote) = result.chars().next_back().filter(|c| matches!(c, '\'' | '"') && tail.starts_with(*c)) {
                    result.pop();
                    rest = &tail[quote.len_utf8()..];
                }
                result.push_str(&quoted_value(&result, replacement, kind));
            } else { result.push_str(replacement); }
        } else { result.push('{'); }
    }
    result.push_str(rest);
    result
}

impl ProfileLayout {
    pub fn deferred(&self) -> bool {
        let options = self.options();
        options.worktree || !options.params.is_empty()
    }

    pub(crate) fn options(&self) -> &Options {
        match self { Self::Pane { options, .. } | Self::Split { options, .. } => options }
    }

    fn substitute(&mut self, values: &BTreeMap<String, String>, profiles: &[Profile]) {
        let options = match self {
            Self::Pane { profile, cwd, options } => {
                if let Some(cwd) = cwd { *cwd = expand(cwd, values, None); }
                let kind = profiles.iter().find(|p| p.id == *profile && p.layout.is_none())
                    .filter(|p| p.ssh.is_none() && !p.is_wsl()).map_or(ShellKind::Unix, |p| shell_kind(&p.command));
                for command in &mut options.commands { *command = expand(command, values, Some(kind)); }
                options
            }
            Self::Split { a, b, options, .. } => { a.substitute(values, profiles); b.substitute(values, profiles); options }
        };
        options.params.clear();
        options.worktree = false;
        if let Some(title) = &mut options.title { *title = expand(title, values, None); }
    }

    pub(crate) fn configure(&self, node: &Node, app: &mut App, focus: &mut Option<PaneId>) {
        match (self, node) {
            (Self::Pane { options, .. }, Node::Leaf(id)) => {
                if options.focus { focus.get_or_insert(*id); }
                if let Some(p) = app.panes.get_mut(id) { p.layout_commands.clone_from(&options.commands); }
            }
            (Self::Split { a, b, .. }, Node::Split { a: left, b: right, .. }) => {
                a.configure(left, app, focus);
                b.configure(right, app, focus);
            }
            _ => {}
        }
    }

    pub fn invalid_profile(&self, profiles: &[Profile]) -> Option<String> {
        match self {
            Self::Pane { profile, .. } => (!profiles.iter().any(|p| p.id == *profile && p.layout.is_none())).then(|| profile.clone()),
            Self::Split { a, b, .. } => a.invalid_profile(profiles).or_else(|| b.invalid_profile(profiles)),
        }
    }
}

pub fn worktree_timeout() -> String {
    crate::i18n::t("Worktree creation timed out. Check the directory and branch before retrying.").into()
}

pub fn worktree_args(repository: &std::path::Path, branch: &str) -> Option<(std::path::PathBuf, Vec<String>)> {
    let valid = !branch.is_empty() && branch.len() <= 180 && !branch.starts_with('-') && !branch.contains("..")
        && branch.split('/').all(|part| !part.is_empty() && !part.starts_with('.') && !part.ends_with('.') && !part.ends_with(".lock"))
        && branch.bytes().all(|b| b.is_ascii_alphanumeric() || b"/_-.".contains(&b));
    if !valid { return None; }
    let folder = format!("{}-{}", repository.file_name()?.to_str()?, branch.replace('/', "-"));
    let target = repository.parent()?.join(folder);
    let args = ["worktree", "add", "-b", branch, "--", target.to_str()?].map(str::to_owned).to_vec();
    Some((target, args))
}

fn asks_for_secret(terminal: &aster_vt::Terminal) -> bool {
    terminal.private_input() || aster_proto::prompt::is_password_prompt(&terminal.prompt_line().0)
}

impl App {
    pub(crate) fn typed_before_layout(&mut self, pane: PaneId, bytes: &[u8]) {
        let Some(pane) = self.panes.get_mut(&pane) else { return };
        if pane.layout_commands.is_empty() || !pane.login_running() || pane.ssh_connecting || !aster_proto::scripts::is_typed(bytes)
            || asks_for_secret(&pane.terminal.lock()) { return; }
        pane.cancel_layout_commands();
        self.toast(crate::i18n::t("Layout commands were skipped: typing ended the login script").into(), TOAST);
    }

    pub fn await_login(&mut self, pane: PaneId) -> Option<std::sync::Arc<std::sync::atomic::AtomicBool>> {
        let pane = self.panes.get_mut(&pane)?;
        let scripted = pane.profile.stream.as_ref().and_then(|stream| stream.login.as_ref()).is_some_and(|steps| !steps.is_empty());
        pane.login = scripted.then(Default::default);
        pane.login_prompt = 0;
        pane.login.clone()
    }

    pub(crate) fn submit_layout(&mut self, request: Request, values: BTreeMap<String,String>) {
        if request.profile.layout.as_ref().is_some_and(|l| l.options().worktree) {
            let folder = values.get("folder").cloned().unwrap_or_default();
            let branch = values.get("branch").cloned().unwrap_or_default();
            if folder.trim().is_empty() || worktree_args(std::path::Path::new("root/repo"), &branch).is_none() {
                self.toast(crate::i18n::t("Choose a repository folder and a valid branch name").to_owned(), TOAST);
                return;
            }
            self.effects.push(Effect::LayoutWorktree(Box::new(Worktree { request, folder, branch, values })));
        } else { self.open_layout_values(request, values); }
    }

    pub fn layout_worktree_ready(&mut self, work: Worktree, result: Result<String, String>) {
        match result {
            Ok(path) => {
                let mut values = work.values;
                values.insert("worktree".into(), path);
                self.open_layout_values(work.request, values);
            }
            Err(error) => self.toast(crate::i18n::tf("Could not create layout worktree: {error}", &[("error", &error)]), TOAST),
        }
    }

    fn open_layout_values(&mut self, mut request: Request, values: BTreeMap<String,String>) {
        if let Some(layout) = request.profile.layout.as_mut() { layout.substitute(&values, &self.profiles); }
        if let Some((side, pane)) = request.split {
            if self.cli_focus(pane) { self.split_with(side, request.profile); return; }
        }
        self.insert_profile_tab(request.profile, request.folder);
    }

    pub(crate) fn start_layout_commands(&mut self, now: Instant) {
        let mut ready = Vec::new();
        for (&id, pane) in &mut self.panes {
            if !pane.layout_ready() { continue; }
            let t = pane.terminal.lock();
            let login = pane.login_running();
            if !login && pane.login.take().is_some() {
                pane.login_prompt = t.prompt_serial();
                pane.layout_due = None;
            }
            let prompt = t.prompt_serial() != pane.login_prompt;
            if !prompt && pane.profile.is_local() && pane.pid.is_none() { continue; }
            let integrated = pane.profile.shell_integration.unwrap_or(pane.profile.is_local() && self.config.terminal.shell_integration);
            let latest = now + if login { LOGIN_WAIT } else { Duration::from_secs(if integrated { 10 } else { 1 }) };
            let due = pane.layout_due.map_or(latest, |due| due.min(latest));
            pane.layout_due = Some(due);
            if (login || !prompt) && now < due { continue; }
            if self.ssh_auth.contains_key(&id) || asks_for_secret(&t) {
                pane.layout_due = Some(now + Duration::from_millis(250));
                continue;
            }
            pane.layout_due = None;
            ready.push((id, std::mem::take(&mut pane.layout_commands)));
        }
        for (pane, commands) in ready {
            for command in commands {
                self.send_paste(pane, &command, 0, 0);
                self.write(pane, vec![b'\r']);
            }
        }
    }
}

#[cfg(test)]
#[path = "../test/layout_start.rs"]
mod tests;
