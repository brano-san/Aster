use crate::app::App;
use crate::folders::Lookup;
use crate::profile::Profile;
use crate::session::{NodeState, ProfileLayout, SessionState};
use crate::snapshots::WindowSnapshot;

fn resolve(cwd: &mut Option<String>, lookup: &mut Option<Lookup>) -> bool {
    if lookup.as_ref().is_some_and(|job| !job.ready()) { return false; }
    if let Some(dir) = lookup.take().and_then(|job| job.folder()) { *cwd = Some(dir); }
    true
}

impl NodeState {
    fn resolve_folders(&mut self) {
        match self {
            Self::Viewer { .. } => {}
            Self::Pane(p) => { resolve(&mut p.cwd, &mut p.lookup); }
            Self::Split { a, b, .. } => { a.resolve_folders(); b.resolve_folders(); }
        }
    }
}

impl SessionState {
    pub fn resolve_folders(&mut self) {
        for window in &mut self.windows {
            for tab in window.tabs.iter_mut().chain(&mut window.closed).chain(window.workspaces.iter_mut().flat_map(|w| w.tabs.iter_mut().chain(&mut w.closed))) {
                tab.root.resolve_folders();
            }
        }
    }
}

pub(crate) fn reserve_hidden_ids<'a>(profiles: &[Profile], hidden: &mut [Profile], layouts: impl Iterator<Item = &'a mut ProfileLayout>) {
    if hidden.is_empty() { return; }
    let mut used: std::collections::HashSet<_> = profiles.iter().map(|p| p.id.clone()).collect();
    let mut renamed = std::collections::HashMap::new();
    for p in hidden {
        if used.insert(p.id.clone()) { continue; }
        let id = (2..).map(|n| format!("{}-{n}", p.id)).find(|id| used.insert(id.clone())).unwrap();
        renamed.insert(std::mem::replace(&mut p.id, id.clone()), id);
    }
    if !renamed.is_empty() {
        for layout in layouts { layout.rename_hidden(&renamed); }
    }
}

impl ProfileLayout {
    fn rename_hidden(&mut self, renamed: &std::collections::HashMap<String, String>) {
        match self {
            Self::Pane { profile, .. } => {
                if let Some(id) = renamed.get(profile) { profile.clone_from(id); }
            }
            Self::Split { a, b, .. } => { a.rename_hidden(renamed); b.rename_hidden(renamed); }
        }
    }

    fn folders_ready(&self) -> bool {
        match self {
            Self::Pane { options, .. } => options.lookup.as_ref().is_none_or(Lookup::ready),
            Self::Split { a, b, .. } => a.folders_ready() && b.folders_ready(),
        }
    }

    fn resolve_folders(&mut self) {
        match self {
            Self::Pane { cwd, options, .. } => { resolve(cwd, &mut options.lookup); }
            Self::Split { a, b, .. } => { a.resolve_folders(); b.resolve_folders(); }
        }
    }
}

pub(crate) enum Action {
    Template(Box<crate::layout_start::Request>, Option<Lookup>),
    Profile(Box<Profile>, Vec<Profile>, Option<Lookup>),
    Snapshot(WindowSnapshot, Vec<Profile>),
}

impl Action {
    fn ready(&mut self) -> bool {
        match self {
            Self::Template(request, lookup) => resolve(&mut request.folder, lookup),
            Self::Profile(profile, _, lookup) => {
                if let Some(layout) = &mut profile.layout {
                    if !layout.folders_ready() { return false; }
                    layout.resolve_folders();
                }
                resolve(&mut profile.cwd, lookup)
            }
            Self::Snapshot(snapshot, ..) => {
                if !snapshot.tabs.iter().chain(snapshot.windows.iter().flat_map(|w| &w.tabs)).all(|tab| tab.layout.folders_ready()) { return false; }
                for tab in snapshot.tabs.iter_mut().chain(snapshot.windows.iter_mut().flat_map(|w| &mut w.tabs)) {
                    tab.layout.resolve_folders();
                }
                true
            }
        }
    }
}

impl App {
    pub(crate) fn queue_folder_action(&mut self, action: Action) {
        self.folder_actions.push_back(action);
        self.finish_folder_actions();
    }

    pub(crate) fn finish_folder_actions(&mut self) {
        while self.folder_actions.front_mut().is_some_and(Action::ready) {
            match self.folder_actions.pop_front().unwrap() {
                Action::Template(request, _) => self.invoke_template(crate::parameters::Invocation::Layout(request)),
                Action::Snapshot(snapshot, hidden) => self.finish_snapshot(snapshot, hidden),
                Action::Profile(mut profile, mut hidden, _) => {
                    if self.config.read_only() { self.warn_read_only_config(); continue; }
                    let mut config = self.config.clone();
                    let id = self.custom_profile_id(&profile.name);
                    profile.id.clone_from(&id);
                    reserve_hidden_ids(&self.profiles, &mut hidden, profile.layout.iter_mut());
                    config.profiles.extend(hidden);
                    config.profiles.push(*profile);
                    self.set_config(config);
                    self.push_save_config();
                    self.select_profile_settings(&id);
                }
            }
        }
    }
}
