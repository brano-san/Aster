use super::*;

pub(super) enum StoreEvent {
    Containers(Vec<Profile>),
    ProfileFiles(Vec<Profile>),
    SshProfiles(u64, Vec<Profile>),
    StreamConnected(WindowId, PaneId),
    SerialSpeed(WindowId, PaneId, u32),
    SerialPorts(WindowId, PaneId, u64, std::io::Result<Vec<(String, String)>>),
    SessionLog(WindowId, PaneId, u64, bool, Option<String>),
    ProjectCommands(WindowId, u64, Result<Option<aster_core::project_commands::Catalog>, String>),
    History(crate::command_history::Reply),
    TypeSecret { window: WindowId, pane: PaneId, session: u64, request: u64, enter: bool, result: Result<Option<String>, VaultIssue> },
    PaneSearch(WindowId, u64, aster_vt::search_index::Update),
    ConfigChanged,
    SessionSearch(WindowId, aster_core::search_sessions::Reply),
    OutputPathError(WindowId),
    EditRefused(WindowId),
    Exported(WindowId, String, Result<PathBuf, String>),
    FileViewer(WindowId, aster_core::file_viewer::Source, Result<std::sync::Arc<aster_core::file_viewer::Document>, String>, Option<usize>, Option<PaneId>, Option<PaneId>),
    SyncToken(WindowId, String, Result<(), String>),
    ArchiveLine(WindowId, PaneId, u64, usize, std::io::Result<String>),
    GitDiff(WindowId, PaneId, u64, Result<aster_core::git_diff::ResultData, String>),
    FileSearch(WindowId, aster_core::file_finder::Update),
    LocalSessionInfo(WindowId, PaneId, Result<aster_core::session_info::SystemInfo, String>),
    ClipboardFailed(WindowId),
    HotkeyRefused(WindowId, String),
    TerminalClipboard(WindowId, PasteTarget, bool, std::io::Result<crate::paste_image::Content>),
    CrashClipboard(WindowId, Result<String, String>),
    ManagedSessions(WindowId, u64, Result<Vec<aster_core::session_manager::Detached>, String>),
    DebugViewer(WindowId, Result<aster_core::debug_output::Loaded, String>),
    TerminalImport(WindowId, u64, Result<aster_core::terminal_import::Reply, String>),
    SchemeFiles(WindowId, Vec<(String, Result<String, String>)>),
    WorkspaceRoot(WindowId, PaneId, String, Option<String>),
    EnvSet(WindowId, PaneId, u64, Option<crate::environment_set::Prepared>),
    LayoutWorktree(WindowId, Box<aster_core::layout_start::Worktree>, Result<String,String>),
    Executable(WindowId, PaneId, u64, u64, Option<String>),
    GitStatus(WindowId, PaneId, u64, Option<aster_core::git_status::GitInfo>),
    Extensions(crate::extensions::Event),
    Launcher(Option<WindowId>, std::io::Result<bool>),
    BackgroundImage { window: WindowId, revision: u64, bitmap: Option<aster_core::background::Bitmap> },
    FontFaces(WindowId, String, Result<Vec<aster_platform::FontFace>, String>),
    FontFamilies { monospace: Vec<String>, all: Vec<String> },
    CommandProbe { request: u64, busy: Option<bool> },
    ForegroundChildren(WindowId, crate::foreground_probe::Answers),
    Vault(VaultUpdate),
    Sync(crate::sync::Event),
    SecretFailed(WindowId, VaultIssue),
    VaultReply(WindowId, u64, Result<VaultReply, VaultIssue>),
    VaultAccess(WindowId, AccessPrompt),
    ConfigEncryption(bool),
    ConfigOpened(WindowId, u64, Result<Box<Config>, VaultIssue>),
    Config(u64, Option<SystemTime>, Result<Option<String>, ()>, Result<Box<Config>, ConfigStatus>),
    ConfigStatus(u64, Option<String>, bool),
    StartMenuShortcut(Option<WindowId>, Result<bool, aster_platform::PlatformError>),
    InstallationError(WindowId, std::io::Error),
    DefaultTerminal(Option<WindowId>, Result<aster_core::default_terminal::State, aster_platform::PlatformError>),
    RawConfigSaved(WindowId, Result<(String, Box<Config>), String>),
    RestartReady(u64, WindowId, Result<PathBuf, String>),
    RestartSessionSaved(u64, Restart, Result<PathBuf, String>),
    Checkpoint(u64, Option<String>),
    DefaultConfig(WindowId, std::io::Result<PathBuf>),
    SshPassword(WindowId, u64, aster_core::ssh::PasswordUpdate),
    SshKeys(WindowId, u64, bool, Option<crate::remote::KeyFiles>),
    SshKeyImported(WindowId, u64, Option<String>),
    Known { window: WindowId, pane: PaneId, key: String, line: usize, known: bool },
    Fill { window: WindowId, pane: PaneId, session: Option<u64>, key: String, request: u64, result: Result<Option<String>, VaultIssue> },
}

impl StoreEvent {
    pub(super) fn follow_pane(&mut self, owner: impl FnOnce(WindowId, PaneId) -> WindowId) {
        let (window, pane) = match self {
            Self::EnvSet(id, pane, ..) | Self::WorkspaceRoot(id, pane, ..) | Self::Executable(id, pane, ..) | Self::GitStatus(id, pane, ..)
            | Self::StreamConnected(id, pane) | Self::SerialSpeed(id, pane, _) | Self::SessionLog(id, pane, ..) | Self::GitDiff(id, pane, ..) | Self::LocalSessionInfo(id, pane, _)
            | Self::TerminalClipboard(id, PasteTarget::ProgramClipboard { pane, .. }, ..)
            | Self::VaultAccess(id, AccessPrompt { session: Some((pane, _)), .. }) => (id, *pane),
            Self::LayoutWorktree(id, work, _) => {
                let Some(pane) = work.split_target() else { return };
                (id, pane)
            }
            Self::FileViewer(id, _, _, _, target, origin) => {
                let Some(pane) = target.or(*origin) else { return };
                (id, pane)
            }
            Self::SerialPorts(..) | Self::ArchiveLine(..) | Self::PaneSearch(..) | Self::Known { .. } | Self::TypeSecret { .. } | Self::Fill { .. } => return,
            Self::TerminalClipboard(..) | Self::VaultAccess(..) | Self::ProjectCommands(..) | Self::SessionSearch(..) | Self::OutputPathError(_) | Self::EditRefused(_) | Self::Exported(..)
            | Self::SyncToken(..) | Self::FileSearch(..) | Self::ClipboardFailed(_) | Self::HotkeyRefused(..) | Self::CrashClipboard(..) | Self::ManagedSessions(..) | Self::DebugViewer(..)
            | Self::TerminalImport(..) | Self::SchemeFiles(..) | Self::BackgroundImage { .. } | Self::FontFaces(..) | Self::SecretFailed(..) | Self::VaultReply(..)
            | Self::ConfigOpened(..) | Self::InstallationError(..) | Self::RawConfigSaved(..) | Self::DefaultConfig(..) | Self::SshPassword(..) | Self::SshKeys(..)
            | Self::SshKeyImported(..) => return,
            Self::Containers(_) | Self::ProfileFiles(_) | Self::SshProfiles(..) | Self::History(_) | Self::ConfigChanged | Self::Extensions(_) | Self::Launcher(..)
            | Self::FontFamilies { .. } | Self::CommandProbe { .. } | Self::ForegroundChildren(..) | Self::Vault(_) | Self::Sync(_) | Self::ConfigEncryption(_)
            | Self::Config(..) | Self::ConfigStatus(..) | Self::StartMenuShortcut(..) | Self::DefaultTerminal(..) | Self::RestartReady(..)
            | Self::RestartSessionSaved(..) | Self::Checkpoint(..) => return,
        };
        *window = owner(*window, pane);
    }
}

pub(super) fn serial_scan_result(id: WindowId, pane: PaneId, scan: u64, result: std::io::Result<Vec<aster_serial::settings::PortInfo>>) -> StoreEvent {
    StoreEvent::SerialPorts(id, pane, scan, result.map(|ports| ports.into_iter().map(|p| (p.name, p.description)).collect()))
}

#[derive(Clone)]
pub(super) struct StoreEvents<W> {
    pub(super) tx: Sender<StoreEvent>,
    pub(super) waker: W,
}

impl<W: Waker> StoreEvents<W> {
    pub(super) fn open<P: Platform>(&self, window: WindowId, target: &str) {
        P::open_with(target, self.open_reply(window));
    }

    pub(super) fn open_reply(&self, window: WindowId) -> aster_platform::open_queue::Completion {
        let events = self.clone();
        Box::new(move |result| {
            if let Err(error) = result {
                tracing::warn!("cannot open resource: {error}");
                events.post(StoreEvent::OutputPathError(window));
            }
        })
    }

    pub(super) fn edit_reply(&self, window: WindowId) -> impl FnOnce(Result<(), crate::edit_open::Failure>) + Send + 'static {
        use crate::edit_open::Failure;
        let events = self.clone();
        move |result| match result {
            Ok(()) => {}
            Err(Failure::Refused) => events.post(StoreEvent::EditRefused(window)),
            Err(Failure::Launch(error) | Failure::Editor(error)) => events.open_reply(window)(Err(error)),
        }
    }

    pub(super) fn save_reply(&self, window: WindowId) -> impl FnOnce(Result<Option<String>, VaultIssue>) + Send + 'static {
        let events = self.clone();
        move |result| {
            if let Err(issue) = result { events.post(StoreEvent::SecretFailed(window, issue)); }
        }
    }

    pub(super) fn request<T: Send + 'static>(&self, name: &str, data: T, run: impl FnOnce(T) -> StoreEvent + Send + 'static, failed: impl FnOnce(T, String) -> StoreEvent) {
        match crate::worker::Worker::prepare(name.into()) {
            Ok(worker) => {
                let events = self.clone();
                worker.run(move || events.post(run(data)));
            }
            Err(error) => {
                tracing::warn!("{name}: {error}");
                self.post(failed(data, error.to_string()));
            }
        }
    }

    pub(super) fn export(&self, window: WindowId, dir: Option<PathBuf>, thread: &str, name: String, write: impl FnOnce(&Path, &str) -> std::io::Result<PathBuf> + Send + 'static) {
        let Some(dir) = dir else {
            return self.post(StoreEvent::Exported(window, name, Err(aster_core::i18n::t("Config folder unavailable").into())));
        };
        self.request(thread, name, move |name| {
            let result = write(&dir, &name).map_err(|e| e.to_string());
            StoreEvent::Exported(window, name, result)
        }, |name, error| StoreEvent::Exported(window, name, Err(error)));
    }

    pub(super) fn file_search(&self, window: WindowId, work: aster_core::file_finder::Work, run: impl FnOnce(aster_core::file_finder::Work) + Send + 'static) {
        let id = work.id;
        let generation = work.generation.clone();
        if let Err(error) = crate::worker::spawn("aster-file-search", move || run(work)) {
            self.post(StoreEvent::FileSearch(window, aster_core::file_finder::Update {
                id, generation: generation.load(std::sync::atomic::Ordering::Acquire), cwd: PathBuf::new(),
                hits: Vec::new(), done: true, error: Some(error.to_string()),
            }));
        }
    }

    pub(super) fn post(&self, event: StoreEvent) {
        let effects = if let StoreEvent::ForegroundChildren(window, _) = &event { Some(*window) } else { None };
        if self.tx.send(event).is_ok() {
            if let Some(id) = effects { self.waker.wake_effects(id); } else { self.waker.wake(); }
        }
    }
}
