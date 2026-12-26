use super::*;

impl<P: Platform> Handler<P> {
    pub(super) fn refresh_containers(&mut self) {
        if self.scanning_containers { return; }
        let events = self.store_events.clone();
        let job = std::thread::Builder::new().name("aster-containers".into()).spawn(move || {
            events.post(StoreEvent::Containers(crate::containers::discover::<P>()));
        });
        match job {
            Ok(_) => self.scanning_containers = true,
            Err(e) => tracing::warn!("container discovery: {e}"),
        }
    }

    pub(super) fn list_font_faces(&self, id: WindowId, family: String) {
        self.store_events.request("aster-font-faces", family, move |family| {
            let faces = P::font_faces(&family);
            StoreEvent::FontFaces(id, family, Ok(faces))
        }, |family, error| StoreEvent::FontFaces(id, family, Err(error)));
    }

    pub(super) fn read_session_info(&self, id: WindowId, pane: PaneId) {
        let events = self.store_events.clone();
        let job = std::thread::Builder::new().name("aster-session-info".into()).spawn(move || {
            events.post(StoreEvent::LocalSessionInfo(id, pane, P::session_info().map_err(|e| e.to_string())));
        });
        if let Err(e) = job { self.store_events.post(StoreEvent::LocalSessionInfo(id, pane, Err(e.to_string()))); }
    }

    pub(super) fn read_crash_report(&mut self, id: WindowId, path: PathBuf) {
        let events = self.store_events.clone();
        let job = std::thread::Builder::new().name("aster-crash-report".into()).spawn(move || {
            events.post(StoreEvent::CrashClipboard(id, std::fs::read_to_string(path).map_err(|e| e.to_string())));
        });
        if let Err(e) = job { if let Some(s) = self.windows.get_mut(&id) { s.app.crash_clipboard(Err(e.to_string())); } }
    }

    pub(super) fn read_managed_sessions(&mut self, id: WindowId, request: u64, kill: Option<u64>) {
        let events = self.store_events.clone();
        let job = std::thread::Builder::new().name("aster-session-manager".into()).spawn(move || {
            let result = crate::pty_host::manage::<P>(kill).map(|sessions| sessions.into_iter().map(|s| aster_core::session_manager::Detached {
                id: s.id, title: s.title, profile_id: s.profile_id, cwd: s.cwd,
            }).collect()).map_err(|e| e.to_string());
            events.post(StoreEvent::ManagedSessions(id, request, result));
        });
        if let Err(e) = job {
            if let Some(state) = self.windows.get_mut(&id) { state.app.managed_sessions(request, Err(e.to_string())); }
        }
    }

    pub(super) fn read_archive(&mut self, id: WindowId, pane: PaneId, request: u64, line: usize, snapshot: Arc<aster_vt::archive::Snapshot>) {
        let events = self.store_events.clone();
        if let Some(state) = self.windows.get_mut(&id) {
            state.archive.submit(snapshot, line, move |result| events.post(StoreEvent::ArchiveLine(id, pane, request, line, result)));
        }
    }

    pub(super) fn read_git_diff(&mut self, id: WindowId, pane: PaneId, version: u64, job: aster_core::git_diff::Job) {
        let Some(state) = self.windows.get_mut(&id).filter(|state| state.app.terminal(pane).is_some()) else { return };
        let closed = state.views.start(pane);
        self.store_events.request("aster-git-diff", job,
            move |job| StoreEvent::GitDiff(id, pane, version, crate::git_diff::run::<P>(job, closed).map_err(|e| e.message())),
            |_, error| StoreEvent::GitDiff(id, pane, version, Err(error)));
    }

    pub(super) fn view_file(&self, id: WindowId, path: PathBuf, target: Option<PaneId>) {
        let origin = self.windows.get(&id).and_then(|s| s.app.block_origin());
        let reply = move |path, result| StoreEvent::FileViewer(id, aster_core::file_viewer::Source::Local(path), result, None, target, origin);
        self.store_events.request("aster-file-viewer", path, move |path| {
            let result = crate::file_viewer::local(&path).map_err(|e| e.message());
            reply(path, result)
        }, |path, error| reply(path, Err(error)));
    }

    pub(super) fn open_output_path(&self, id: WindowId, viewer: bool, target: String, editor: String, folder: impl FnOnce() -> Option<String> + Send + 'static) {
        let origin = self.windows.get(&id).and_then(|s| s.app.block_origin());
        let events = self.store_events.clone();
        aster_platform::open_queue::launch(move || {
            let cwd = folder();
            if viewer {
                if let Some((path, location)) = crate::output_path::local_target(&target, cwd.as_deref()).filter(|(p, _)| p.is_file()) {
                    let result = crate::file_viewer::local(&path).map_err(|e| e.message());
                    events.post(StoreEvent::FileViewer(id, aster_core::file_viewer::Source::Local(path), result, location.map(|l| l.line as usize), None, origin));
                    return Ok(None);
                }
            }
            crate::output_path::open::<P>(&target, cwd.as_deref(), &editor, |path| events.open::<P>(id, path))
        }, self.store_events.open_reply(id));
    }

    pub(super) fn import_from_terminal(&self, id: WindowId, request_id: u64, request: aster_core::terminal_import::Request) {
        let events = self.store_events.clone();
        let job = std::thread::Builder::new().name("aster-terminal-import".into()).spawn(move || {
            events.post(StoreEvent::TerminalImport(id, request_id, crate::terminal_import::read::<P>(request)));
        });
        if let Err(e) = job { self.store_events.post(StoreEvent::TerminalImport(id, request_id, Err(e.to_string()))); }
    }

    pub(super) fn probe_command(&mut self, id: WindowId, request: u64, pids: Vec<u32>) {
        let events = self.store_events.clone();
        let started = std::thread::Builder::new().name("aster-command-probe".into()).spawn(move || {
            let busy = P::probe_children(&pids).ok().map(|names| !names.is_empty());
            events.post(StoreEvent::CommandProbe { request, busy });
        });
        if let Err(e) = started {
            tracing::error!("command probe: {e}");
            if let Some(state) = self.windows.get_mut(&id) {
                state.app.command_probe_finished(request, None);
            }
        } else {
            self.command_routes.start(request, id);
        }
    }

    pub(super) fn find_workspace_root(&self, id: WindowId, pane: PaneId, dir: String) {
        self.store_events.request("aster-workspace-root", dir, move |dir| {
            let root = crate::git_info::root::<P>(&dir);
            StoreEvent::WorkspaceRoot(id, pane, dir, root)
        }, |dir, _| StoreEvent::WorkspaceRoot(id, pane, dir, None));
    }

    pub(super) fn create_layout_worktree(&self, id: WindowId, work: Box<aster_core::layout_start::Worktree>) {
        self.store_events.request("aster-layout-worktree", work, move |work| {
            let result = crate::git_info::worktree::<P>(&work.folder, &work.branch);
            StoreEvent::LayoutWorktree(id, work, result)
        }, |work, error| StoreEvent::LayoutWorktree(id, work, Err(error)));
    }

    pub(super) fn load_background_image(&mut self, id: WindowId, revision: u64, path: String) {
        let mut path = PathBuf::from(path);
        if path.is_relative() {
            if let Some(base) = self.config_path.as_deref().and_then(std::path::Path::parent) {
                path = base.join(path);
            }
        }
        let events = self.store_events.clone();
        if let Err(error) = crate::background::request(path, move |bitmap| {
            events.post(StoreEvent::BackgroundImage { window: id, revision, bitmap });
        }) {
            tracing::warn!("background image worker: {error}");
            if let Some(state) = self.windows.get_mut(&id) {
                state.app.background_image_loaded(revision, None);
            }
        }
    }

    pub(super) fn workspace_root_found(&mut self, id: WindowId, pane: PaneId, dir: String, root: Option<String>) {
        if let Some(state) = self.windows.get_mut(&id) {
            state.app.workspace_folder_found(pane, &dir);
            if let Some(root) = root { state.app.workspace_root_resolved(pane, &dir, &root); }
        }
    }

    pub(super) fn git_status_ready(&mut self, id: WindowId, pane: PaneId, request: u64, info: Option<aster_core::git_status::GitInfo>) {
        self.tasks.status.finish(pane, request);
        self.start_status_checks();
        if let Some(state) = self.windows.get_mut(&id) {
            state.app.set_git_status(pane, request, info);
        }
    }

    pub(super) fn font_faces_ready(&mut self, window: WindowId, family: String, result: Result<Vec<aster_platform::FontFace>, String>) {
        if let Some(state) = self.windows.get_mut(&window) {
            match result {
                Ok(faces) => state.app.set_font_faces(family, faces),
                Err(error) => state.app.font_faces_failed(&family, &error),
            }
        }
    }

    pub(super) fn font_families_ready(&mut self, monospace: Vec<String>, all: Vec<String>) {
        for state in self.windows.values_mut() {
            state.app.set_font_families(monospace.clone(), all.clone());
        }
        self.font_families = Some((monospace, all));
    }

    pub(super) fn history_ready(&mut self, reply: crate::command_history::Reply) {
        match reply {
            crate::command_history::Reply::Loaded(id, answer) => {
                if let (Some(state), Some((request, result))) = (self.windows.get_mut(&id), answer.take()) {
                    state.app.history_loaded(request, result);
                }
            }
            crate::command_history::Reply::Error(id, error) => {
                if let Some(state) = self.windows.get_mut(&id) { state.app.command_history_error(&error); }
            }
        }
    }

    pub(super) fn start_suggestion(&mut self) {
        let Some((job, stopped)) = self.tasks.suggestions.next() else { return };
        let crate::latest::Job { window, pane, request: seq, data: (generation, word) } = job;
        self.store_events.request("aster-executable", word, move |word| {
            let name = crate::executable_names::find(&word).filter(|_| !stopped.load(std::sync::atomic::Ordering::Acquire));
            StoreEvent::Executable(window, pane, generation, seq, name)
        }, |_, _| StoreEvent::Executable(window, pane, generation, seq, None));
    }

    pub(super) fn start_status_checks(&mut self) {
        while let Some((job, stopped)) = self.tasks.status.next() {
            let crate::latest::Job { window, pane, request, data: dir } = job;
            self.store_events.request("aster-git", dir,
                move |dir| StoreEvent::GitStatus(window, pane, request, crate::git_info::read::<P>(&dir, stopped)),
                |_, _| StoreEvent::GitStatus(window, pane, request, None));
        }
    }
}
