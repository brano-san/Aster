use crate::app::{App, Effect, TOAST};
use crate::i18n::tf;
use crate::overlay::{OverlayKind, Pick};
use crate::panes::PaneId;
use crate::parameters::Invocation;
use serde::Deserialize;
use std::path::PathBuf;

const PREFIX: &str = "project:";
const TRUST: &str = "project:trust";

#[derive(Clone, Debug, Deserialize)]
pub struct Command {
    pub name: String,
    pub text: String,
    #[serde(default)]
    pub description: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub path: PathBuf,
    pub digest: String,
}

#[derive(Clone, Debug)]
pub struct Catalog {
    pub identity: Identity,
    pub trusted: bool,
    pub commands: Vec<Command>,
}

#[derive(Clone, Debug)]
pub struct Request {
    pub cwd: Option<String>,
    pub pid: Option<u32>,
    pub fallback: Option<String>,
    pub grant: Option<Identity>,
}

#[derive(Clone, Debug)]
pub(crate) struct Project {
    id: u64,
    pane: PaneId,
    request: Request,
    catalog: Option<Catalog>,
}

impl Catalog {
    fn picks(&self) -> impl Iterator<Item = Pick> + '_ {
        let ask = (!self.trusted).then(|| Pick {
            label: tf("Trust project commands from {path}?", &[("path", &self.identity.path.to_string_lossy())]), value: TRUST.into(), ..Pick::default()
        });
        ask.into_iter().chain(self.commands.iter().enumerate().map(|(i, command)| Pick {
            label: tf("Project > {name}", &[("name", &command.name)]), hint: command.description.clone(), value: format!("{PREFIX}{i}"),
            disabled: !self.trusted, ..Pick::default()
        }))
    }
}

impl App {
    pub(crate) fn request_project_palette(&mut self) {
        let Some(pane) = self.focused_pane() else { return };
        let Some(p) = self.panes.get(&pane) else { return };
        if !p.profile.is_local() || p.profile.is_wsl() || p.profile.id.starts_with("ssh:") || p.profile.viewer { return; }
        let request = Request { cwd: p.terminal.lock().cwd().map(str::to_owned), pid: p.cwd_probe_pid(), fallback: p.profile.cwd.clone(), grant: None };
        if request.cwd.is_none() && request.pid.is_none() && request.fallback.is_none() { return; }
        let id = crate::search_sessions::next_id();
        if let Some(o) = &mut self.overlay { o.project = Some(Project { id, pane, request: request.clone(), catalog: None }); }
        self.push(Effect::ProjectCommands(id, request));
    }

    pub fn project_commands_loaded(&mut self, id: u64, result: Result<Option<Catalog>, String>) {
        let focused = self.focused_pane();
        let Some(o) = self.overlay.as_mut().filter(|o| o.kind == OverlayKind::Commands) else { return };
        let Some(project) = o.project.as_mut().filter(|p| p.id == id && Some(p.pane) == focused) else { return };
        let catalog = match result {
            Ok(catalog) => catalog,
            Err(error) => { self.toast(tf("Could not load project commands: {error}", &[("error", &error)]), TOAST); return; }
        };
        project.catalog = catalog;
        let picks = project.catalog.iter().flat_map(Catalog::picks).collect::<Vec<_>>();
        let selected = o.selected_value();
        let mut items: Vec<_> = o.items.iter().filter(|p| !p.value.starts_with(PREFIX)).cloned().collect();
        items.splice(0..0, picks);
        o.replace_results(items);
        if let Some(index) = o.shown.iter().position(|(i, _)| Some(&o.items[*i].value) == selected.as_ref()) { o.select(index); }
        self.dirty = true;
    }

    pub(crate) fn choose_project_command(&mut self, value: &str) -> bool {
        let Some(index) = value.strip_prefix(PREFIX) else { return false };
        let focused = self.focused_pane();
        let Some(project) = self.overlay.as_mut().and_then(|o| o.project.as_mut()).filter(|p| Some(p.pane) == focused) else { return true };
        let Some(catalog) = &project.catalog else { return true };
        if value == TRUST && !catalog.trusted {
            let mut request = project.request.clone();
            request.grant = Some(catalog.identity.clone());
            project.id = crate::search_sessions::next_id();
            let id = project.id;
            self.push(Effect::ProjectCommands(id, request));
        } else if catalog.trusted {
            let Some(command) = index.parse::<usize>().ok().and_then(|i| catalog.commands.get(i)) else { return true };
            let text = command.text.clone();
            self.overlay = None;
            self.dirty = true;
            self.invoke_template(Invocation::Paste { text, run: true });
        }
        true
    }
}
