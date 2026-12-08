use crate::app::{App, Effect, TOAST};
use crate::panes::{Node, PaneId, Side};
use crate::profile::Profile;
use crate::session::ProfileLayout;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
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

fn expand(source: &str, values: &BTreeMap<String, String>) -> String {
    let mut result = String::new();
    let mut rest = source;
    while let Some(open) = rest.find('{') {
        result.push_str(&rest[..open]);
        rest = &rest[open+1..];
        if let Some((replacement, tail)) = rest.split_once('}').and_then(|(name, tail)| Some((values.get(name)?, tail))) {
            result.push_str(replacement);
            rest = tail;
        } else { result.push('{'); }
    }
    result.push_str(rest);
    result
}

impl ProfileLayout {
    pub(crate) fn options(&self) -> &Options {
        match self { Self::Pane { options, .. } | Self::Split { options, .. } => options }
    }

    fn substitute(&mut self, values: &BTreeMap<String, String>) {
        let options = match self {
            Self::Pane { cwd, options, .. } => {
                if let Some(cwd) = cwd { *cwd = expand(cwd, values); }
                options
            }
            Self::Split { a, b, options, .. } => { a.substitute(values); b.substitute(values); options }
        };
        options.params.clear();
        options.worktree = false;
        if let Some(title) = &mut options.title { *title = expand(title, values); }
        for command in &mut options.commands { *command = expand(command, values); }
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

impl App {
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
        if let Some(layout) = request.profile.layout.as_mut() { layout.substitute(&values); }
        if let Some((side, pane)) = request.split {
            if self.cli_focus(pane) { self.split_with(side, request.profile); return; }
        }
        self.insert_profile_tab(request.profile, request.folder);
    }

    pub(crate) fn start_layout_commands(&mut self, now: Instant) {
        let mut ready = Vec::new();
        for (&id, pane) in &mut self.panes {
            if pane.layout_commands.is_empty() || pane.pending.is_some() || pane.ssh_connecting || pane.exited.is_some() { continue; }
            let t = pane.terminal.lock();
            let prompt = t.prompt_serial() != 0;
            if !prompt && pane.profile.is_local() && pane.pid.is_none() { continue; }
            if !prompt && now < *pane.layout_due.get_or_insert(now + Duration::from_secs(1)) { continue; }
            pane.layout_due = None;
            let commands = std::mem::take(&mut pane.layout_commands);
            if !t.private_input() { ready.push((id, commands)); }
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
