use crate::config_file::{with_access, ConfigAccess};
use crate::session_store::closed_only;
use crate::update::Restart;
use crate::launch_queue::{Admission, LaunchQueue, QueuedLaunch};
use crate::session::{Exit, Session};
use crate::secrets::{Secrets, Reply, SecretUse, System, VaultCommand, VaultUpdate, VaultWorker, WindowSecrets};
use aster_core::app::{App, Effect};
use aster_core::config::Config;
use aster_core::config::StartState;
use aster_core::config_notice::ConfigStatus;
use aster_core::input::{Event, HitArea, PasteTarget};
use aster_core::panes::PaneId;
use aster_core::profile::{Profile, ProfileKind};
use aster_core::settings::{RestartSettings, VaultIssue, VaultView};
use aster_core::vault_settings::VaultReply;
use aster_core::session::{SessionState, WindowState};
use aster_gfx::text::{Gfx, TextBackend};
use aster_core::config::{Dock, SshClient};
use aster_core::keymap::Chord;
use aster_platform::{DockSpec, Edge, Platform, RenderError, Renderer, SpawnRequest, Waker, Window, WindowHandler, WindowId, WindowOptions, WindowSystem};
use crossbeam_channel::{unbounded, Receiver, Sender};
use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

pub(crate) const ATLAS: u32 = 4096;

type RemoteInput = tokio::sync::mpsc::UnboundedSender<aster_ssh::console::Input>;
type RemoteFile = (WindowId, PaneId, RemoteInput, crate::remote::Delivery);

type Win<P> = <<P as Platform>::Windows as WindowSystem>::Window;
type Device<P> = <<P as Platform>::Renderer as Renderer>::Device;

fn maintain_sessions(event: &Event) -> bool {
    !matches!(event, Event::MouseMove { .. } | Event::MouseLeave)
}

fn session_effect(effect: &Effect) -> bool {
    !matches!(effect, Effect::Cursor(_) | Effect::Timer(_))
}

type InputReply = std::sync::mpsc::Sender<Result<String, String>>;

struct State<P: Platform> {
    queued: VecDeque<(Vec<Effect>, Option<InputReply>)>,
    preview: Option<PaneId>,
    pastes: crate::paste_image::Order,
    imports: (crossbeam_channel::Sender<()>, crossbeam_channel::Receiver<()>),
    app: App,
    gfx: Gfx<P::Text>,
    renderer: Option<P::Renderer>,
    surface: crate::render_state::Retry,
    quake: crate::quake::Quake,
    views: crate::git_diff::Views,
    archive: crate::archive_reveal::Worker,
    activate_after_move: bool,
    flow: crate::session::OutputFlow,
    output: HashMap<PaneId, crate::session::RawOutput>,
}

use crate::window_requests::WindowContent;

enum SearchWork {
    Pane(aster_core::search::Request),
    Sessions(aster_core::search_sessions::Request),
}

type Workers = (VaultWorker, crate::extensions::Worker, crate::local_spawn::Worker, std::thread::JoinHandle<()>, Arc<crate::update::Publication>, crate::paste_image::Shutdown);

enum StoreEvent {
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
    fn follow_pane(&mut self, owner: impl FnOnce(WindowId, PaneId) -> WindowId) {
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

fn serial_scan_result(id: WindowId, pane: PaneId, scan: u64, result: std::io::Result<Vec<aster_serial::settings::PortInfo>>) -> StoreEvent {
    StoreEvent::SerialPorts(id, pane, scan, result.map(|ports| ports.into_iter().map(|p| (p.name, p.description)).collect()))
}

#[derive(Clone)]
struct StoreEvents<W> {
    tx: Sender<StoreEvent>,
    waker: W,
}

impl<W: Waker> StoreEvents<W> {
    fn open<P: Platform>(&self, window: WindowId, target: &str) {
        P::open_with(target, self.open_reply(window));
    }

    fn open_reply(&self, window: WindowId) -> aster_platform::open_queue::Completion {
        let events = self.clone();
        Box::new(move |result| {
            if let Err(error) = result {
                tracing::warn!("cannot open resource: {error}");
                events.post(StoreEvent::OutputPathError(window));
            }
        })
    }

    fn edit_reply(&self, window: WindowId) -> impl FnOnce(Result<(), crate::edit_open::Failure>) + Send + 'static {
        use crate::edit_open::Failure;
        let events = self.clone();
        move |result| match result {
            Ok(()) => {}
            Err(Failure::Refused) => events.post(StoreEvent::EditRefused(window)),
            Err(Failure::Launch(error) | Failure::Editor(error)) => events.open_reply(window)(Err(error)),
        }
    }

    fn save_reply(&self, window: WindowId) -> impl FnOnce(Result<Option<String>, VaultIssue>) + Send + 'static {
        let events = self.clone();
        move |result| {
            if let Err(issue) = result { events.post(StoreEvent::SecretFailed(window, issue)); }
        }
    }

    fn request<T: Send + 'static>(&self, name: &str, data: T, run: impl FnOnce(T) -> StoreEvent + Send + 'static, failed: impl FnOnce(T, String) -> StoreEvent) {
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

    fn export(&self, window: WindowId, dir: Option<PathBuf>, thread: &str, name: String, write: impl FnOnce(&Path, &str) -> std::io::Result<PathBuf> + Send + 'static) {
        let Some(dir) = dir else {
            return self.post(StoreEvent::Exported(window, name, Err(aster_core::i18n::t("Config folder unavailable").into())));
        };
        self.request(thread, name, move |name| {
            let result = write(&dir, &name).map_err(|e| e.to_string());
            StoreEvent::Exported(window, name, result)
        }, |name, error| StoreEvent::Exported(window, name, Err(error)));
    }

    fn file_search(&self, window: WindowId, work: aster_core::file_finder::Work, run: impl FnOnce(aster_core::file_finder::Work) + Send + 'static) {
        let id = work.id;
        let generation = work.generation.clone();
        if let Err(error) = crate::worker::spawn("aster-file-search", move || run(work)) {
            self.post(StoreEvent::FileSearch(window, aster_core::file_finder::Update {
                id, generation: generation.load(std::sync::atomic::Ordering::Acquire), cwd: PathBuf::new(),
                hits: Vec::new(), done: true, error: Some(error.to_string()),
            }));
        }
    }

    fn post(&self, event: StoreEvent) {
        let effects = if let StoreEvent::ForegroundChildren(window, _) = &event { Some(*window) } else { None };
        if self.tx.send(event).is_ok() {
            if let Some(id) = effects { self.waker.wake_effects(id); } else { self.waker.wake(); }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConfigStartup {
    Ready,
    Prompt,
    Skipped,
}

struct AccessPrompt {
    session: Option<(PaneId, Receiver<()>)>,
    issue: Option<VaultIssue>,
    reply: Reply<Option<String>>,
}

pub struct Handler<P: Platform> {
    sleep_guard: Option<P::SleepGuard>,
    geometry_window: Option<WindowId>,
    pub(crate) pending_placement: Arc<Mutex<Option<aster_platform::Placement>>>,
    pub(crate) locked_placement: Option<aster_platform::Placement>,
    local_hostname: Option<String>,
    downloads: PathBuf,
    extensions: crate::extensions::Host,
    extension_actions: crate::extension_actions::Pending,
    offered_grants: std::rc::Rc<std::cell::RefCell<Vec<aster_core::extensions::Grant>>>,
    installed_extensions: Arc<aster_core::extensions::Snapshot>,
    desktop: crate::desktop::Worker,
    launcher_installed: Option<bool>,
    default_terminal: aster_core::default_terminal::State,
    font_families: Option<(Vec<String>, Vec<String>)>,
    config: Config,
    restart_baseline: RestartSettings,
    profiles: Vec<Profile>,
    sources: crate::profile_sources::Sources,
    scanning_containers: bool,
    profile_files: Sender<()>,
    waker: <P::Windows as WindowSystem>::Waker,
    device: Option<Device<P>>,
    windows: HashMap<WindowId, State<P>>,
    pane_ids: Arc<std::sync::atomic::AtomicU64>,
    transfer_ids: Arc<std::sync::atomic::AtomicU64>,
    sessions: HashMap<(WindowId, PaneId), Session>,
    scans: crate::serial::Scans,
    notifications: crate::store_routes::Notifications,
    serials: HashMap<(WindowId, PaneId), crate::serial::Serial>,
    exits: Receiver<Exit>,
    remotes: HashMap<(WindowId, PaneId), crate::remote_reads::Control>,
    paste_images: crate::paste_image::Worker,
    file_tx: Sender<RemoteFile>,
    file_rx: Receiver<RemoteFile>,
    note_tx: Sender<crate::session::SessionNote>,
    note_rx: Receiver<crate::session::SessionNote>,
    local_spawns: crate::local_spawn::LocalSpawns,
    exit_tx: Sender<Exit>,
    config_path: Option<PathBuf>,
    config_access: Arc<Mutex<ConfigAccess>>,
    config_startup: ConfigStartup,
    startup_config: Option<(WindowId, Box<Config>)>,
    software_rendering: bool,
    config_stamp: Option<SystemTime>,
    config_watch: Sender<Vec<PathBuf>>,
    writes: crate::config_file::SettingsWrites,
    raw_save_pending: bool,
    secrets: Secrets,
    vault_view: VaultView,
    sync: crate::sync::Worker,
    sync_view: aster_core::sync::View,
    sync_requested: Option<(aster_core::sync::Preferences, Arc<std::sync::atomic::AtomicBool>)>,
    vault_access: HashMap<WindowId, VecDeque<AccessPrompt>>,
    command_routes: crate::foreground_probe::Routes,
    foreground: crate::foreground_probe::Probe,
    tasks: crate::latest::Tasks,
    store_events: StoreEvents<<P::Windows as WindowSystem>::Waker>,
    store_rx: Receiver<StoreEvent>,
    exports: crate::session::Exports,
    history_jobs: crate::command_history::Queue,
    search_requests: crate::search_queue::Queue<SearchWork>,
    pending: Vec<WindowState>,
    window_content: crate::window_requests::Requests,
    first_run: bool,
    closing_session: bool,
    retry_save: bool,
    retired: crate::session_store::Retired,
    final_save: Option<crate::restart::FinalSave>,
    session_save: Option<std::sync::mpsc::Receiver<()>>,
    restart_revision: crate::restart::Revision,
    session_destination: Option<crate::session_store::Destination>,
    checkpoint: Option<crate::session_store::Store>,
    idle_uploads: crate::render_state::IdleUploads,
    checkpoint_schedule: crate::session_store::Schedule,
    applied: crate::quake::Applied,
    window_prefs_dirty: bool,
    pub(crate) crash: Option<crate::crash::Notice>,
    extension_startup: crate::crash::ExtensionStartup,
    queries: Option<std::sync::mpsc::Receiver<aster_platform::instance::Query>>,
    launches: LaunchQueue,
    waiting_queries: Vec<aster_platform::instance::Query>,
    last_focused: Option<WindowId>,
    recent: Vec<String>,
    recent_folders: Vec<String>,
    jump_list: Option<aster_core::jump_list::JumpList>,
    updates: crate::update::UpdateWorker,
    shell_integration: crate::shell_integration::ShellIntegration,
    start_menu_shortcut: bool,
    installation: aster_core::installation::State,
    installation_quit: bool,
    restarting: bool,
    restart_preparing: bool,
    restart_wait: Option<(Restart, PathBuf, std::time::Instant)>,
}

fn capturing() -> bool {
    std::env::var_os("ASTER_CAPTURE").is_some() && std::env::var_os("ASTER_CAPTURE_SESSION").is_none()
}


fn clear_on_connect(terminal: &aster_core::app::Shared, enabled: bool, waker: impl Waker) -> impl FnOnce() + Send + 'static {
    let screen = enabled.then(|| terminal.clone());
    move || {
        if let Some(screen) = screen {
            screen.lock().feed(b"\x1b[H\x1b[2J");
            waker.wake();
        }
    }
}

fn cli_input(app: &mut App, pane: PaneId, payload: String, ready: bool) -> Result<Vec<Effect>, String> {
    if !ready { return Err("pane does not accept input".into()); }
    app.cli_send(pane, payload);
    Ok(app.take_effects())
}

fn recycle_effects(app: Option<&mut App>, effects: Vec<Effect>) {
    if let Some(app) = app { app.recycle_effects(effects); }
}

fn install_close_probe(app: &mut App, probe: aster_core::app::ChildrenBatchProbe) {
    app.set_children_batch_probe(probe);
}

fn publish_accessibility(window: &impl Window, tree: impl FnOnce() -> aster_core::accessibility::Tree) -> bool {
    let active = window.accessibility_active();
    if active { window.update_accessibility(tree()); }
    active
}

fn initialize_tabs(app: &mut App, saved: Option<WindowState>, first: bool, command: Option<&crate::cli::Command>) {
    use crate::cli::Command;
    let restored = saved.is_some_and(|state| app.restore(&state));
    let open_default = match command {
        Some(Command::Paste { .. } | Command::PastePath { .. }) => app.tab_count() == 0,
        Some(Command::Window | Command::Hidden) | None => !restored && (!first || app.config().terminal.open_on_start),
        _ => false,
    };
    if open_default {
        app.open_default_tab();
    }
}

fn close_with_placement(primary: bool, fullscreen: bool, docked: bool, save: impl FnOnce(), close: impl FnOnce()) {
    if primary && !fullscreen && !docked { save(); }
    close();
}

fn defer_forward(queue: &mut Vec<String>, request: crate::cli::Request, print_id: bool) -> Result<String, String> {
    use crate::cli::Command;
    if print_id || matches!(request.command, Command::Profile { .. } | Command::Run { .. }) {
        return Err("configuration is locked".into());
    }
    queue.push(request.encode());
    Ok(String::new())
}

fn launch_pane(app: &mut App, command: crate::cli::Command, cwd: Option<String>, require_id: bool) -> Result<Option<PaneId>, String> {
    use crate::cli::Command;
    let previous = app.cli_focused_id();
    match command {
        Command::Profile { name } => {
            use aster_core::session::ProfileLayout;
            let deferred = app.find_profile(&name).and_then(|profile| profile.layout).as_ref().is_some_and(ProfileLayout::deferred);
            if deferred && require_id { return Err("no pane opened".into()); }
            if !app.open_named_profile(&name) { return Err("unknown profile or invalid launch".into()); }
            if deferred { return Ok(None); }
        }
        Command::Run { command, dir, pause } if !command.is_empty() => app.run_task(&command, dir.or(cwd), pause),
        _ => return Err("unknown profile or invalid launch".into()),
    }
    app.cli_focused_id().filter(|pane| Some(*pane) != previous).map(Some).ok_or_else(|| "no pane opened".into())
}

fn serve_request(app: &mut App, request: crate::cli::Request) -> bool {
    use crate::cli::Command;
    match request.command {
        Command::Window => return false,
        Command::Hidden | Command::InstallationQuit => return true,
        Command::RecordVtFixture => app.open_fixture_recording_tab(),
        Command::View { path } => app.request_file_view(path.into()),
        Command::Open { dir } => app.open_folder(dir),
        Command::Run { command, dir, pause } => app.run_task(&command, dir.or(request.cwd), pause),
        Command::DelegatedConsole { token } => app.open_delegated_console(token),
        Command::Profile { name } => {
            app.open_named_profile(&name);
        }
        Command::RecentProfile { number } => { app.open_recent_profile(number); }
        Command::QuickConnect { provider, query } => { app.cli_quick_connect(provider, &query); }
        Command::Paste { text } => app.paste(text),
        Command::PastePath { path } => app.paste_path(&path),
    }
    true
}

fn populate_window(app: &mut App, saved: Option<WindowState>, first: bool, request: Option<crate::cli::Request>, first_run: bool, queued: QueuedLaunch) {
    let normal = matches!(queued, QueuedLaunch::None);
    match queued {
        QueuedLaunch::None => initialize_tabs(app, saved, first, request.as_ref().map(|r| &r.command)),
        QueuedLaunch::OpensTab => { if let Some(state) = saved { app.restore(&state); } }
        QueuedLaunch::Paste { request, deadline, message } => {
            initialize_tabs(app, saved, first, Some(&request.command));
            let result = if crate::cli::now_ms() >= deadline {
                Err("launch request expired".into())
            } else if !app.startup_paste_ready() {
                Err("no pane available for paste".into())
            } else {
                serve_request(app, request);
                Ok(String::new())
            };
            let _ = message.reply.send(result);
        }
    }
    if first_run {
        if app.tab_count() == 0 && normal && request.is_none() { app.open_default_tab(); }
        app.open_welcome();
    }
    if first && !crate::update::restarted() {
        app.check_updates_on_start();
    }
    if let Some(request) = request {
        if matches!(request.command, crate::cli::Command::Paste { .. } | crate::cli::Command::PastePath { .. }) && !app.startup_paste_ready() {
            tracing::warn!("no pane available for startup paste");
            return;
        }
        serve_request(app, request);
    }
}


impl<P: Platform> Handler<P> {
    pub fn new(config: Config, waker: <P::Windows as WindowSystem>::Waker, encrypted: bool, first_run: bool, extension_startup: crate::crash::ExtensionStartup) -> std::io::Result<(Self, Workers)> {
        let (paste_images, paste_shutdown) = crate::paste_image::Worker::start(|| {
            crate::paste_image::cleanup();
            if let Err(error) = aster_ssh::edit_copies::remove_old(&aster_ssh::edit_copies::directory(), std::time::SystemTime::now()) {
                tracing::warn!("edit copy cleanup: {error}");
            }
        })?;
        let mut sources = crate::profile_sources::Sources::new(P::shells(), P::ssh_command());
        if let Some((_, command)) = sources.switch(config.ssh.client) {
            sources.ssh = crate::ssh_profiles::discover::<P>(&command, crate::config_dir::<P>());
        }
        sources.serial = crate::serial::profiles(crate::serial::ports());
        let mut profile_files = crate::profile_files::ProfileFiles::default();
        let profile_dir = crate::config_dir::<P>().map(|dir| dir.join("profiles.d"));
        sources.files = profile_files.load(profile_dir.as_deref());
        let profiles = sources.profiles();
        for error in &profile_files.errors {
            tracing::warn!("profiles.d: {error}");
        }
        let (exit_tx, exits) = unbounded();
        let (file_tx, file_rx) = crossbeam_channel::bounded(crate::remote::MAX_DELIVERIES);
        let (note_tx, note_rx) = unbounded();
        let (local_spawns, local_worker) = crate::local_spawn::LocalSpawns::new()?;
        let config_path = crate::config_path::<P>();
        let path = config_path.clone();
        let config_access = Arc::new(Mutex::new(ConfigAccess::default()));
        let access = config_access.clone();
        let config_startup = if encrypted { ConfigStartup::Prompt } else { ConfigStartup::Ready };
        let (tx, store_rx) = unbounded();
        let store_events = StoreEvents { tx, waker: waker.clone() };
        let profile_events = store_events.clone();
        let profile_files = profile_files.start(profile_dir, move |rows| profile_events.post(StoreEvent::ProfileFiles(rows)))?;
        let watch_events = store_events.clone();
        let config_watch = crate::config_watch::start(config_path.clone(), move || watch_events.post(StoreEvent::ConfigChanged))?;
        let history_events = store_events.clone();
        let (history_jobs, history_worker) = crate::command_history::start(crate::config_dir::<P>().map(|dir| dir.join("history.jsonl")), move |reply| history_events.post(StoreEvent::History(reply)))?;
        let search_events = store_events.clone();
        let search_requests = crate::search_queue::start(move |id, request| {
            match request {
                SearchWork::Pane(request) => request.run(|job, update| search_events.post(StoreEvent::PaneSearch(id, job, update))),
                SearchWork::Sessions(request) => if let Some(reply) = request.run() {
                    search_events.post(StoreEvent::SessionSearch(id, reply));
                }
            }
        })?;
        let sync_events = store_events.clone();
        let sync = crate::sync::Worker::start::<P>(config_path.clone(), config_access.clone(), move |event| sync_events.post(StoreEvent::Sync(event)))?;
        let fonts = store_events.clone();
        if let Err(e) = std::thread::Builder::new().name("aster-font-families".into()).spawn(move || {
            fonts.post(StoreEvent::FontFamilies { monospace: P::font_families(true), all: P::font_families(false) });
        }) {
            tracing::warn!("font family worker: {e}");
        }
        let events = store_events.clone();
        let config_events = store_events.clone();
        let vault_view = VaultView { configured: !config.vault.sealed.is_empty(), ..VaultView::default() };
        let (secrets, worker) = Secrets::start(Arc::new(System::<P>::default()), config.vault.sealed.clone(), config.vault.remember_minutes, move |expected, sealed, rekey| {
            let Some(path) = &path else { return false };
            match with_access(&access, |guard| guard.save_vault(path, expected, sealed, rekey)) {
                Ok(encrypted) => {
                    config_events.post(StoreEvent::ConfigEncryption(encrypted));
                    true
                }
                Err(e) => {
                    tracing::error!("{}: {e}", path.display());
                    false
                }
            }
        }, move |update| events.post(StoreEvent::Vault(update)))?;
        let restore = encrypted || config.terminal.recover_tabs || config.terminal.persistent_sessions || crate::update::restarted();
        let (session_destination, saved) = if let Some(path) = crate::session_path::<P>().filter(|_| !capturing()) {
            let (destination, saved) = crate::session_store::open(path, restore, encrypted || config.terminal.remember_closed_tabs);
            (Some(destination), saved)
        } else { (None, SessionState::default()) };
        let recent = saved.recent;
        let recent_folders = saved.recent_folders;
        let pending = saved.windows;
        if !encrypted && config.terminal.persistent_sessions && !capturing() {
            local_spawns.prepare_restore::<P>(&pending);
        }
        let update_waker = waker.clone();
        let publication = Arc::default();
        let updates = crate::update::UpdateWorker::start::<P>(Arc::new(move || update_waker.wake()), Arc::clone(&publication))?;
        let restart_baseline = RestartSettings::from_config(&config);
        let desktop = crate::desktop::Worker::start()?;
        let launcher_installed = cfg!(target_os = "linux").then_some(false);
        if cfg!(windows) {
            let events = store_events.clone();
            desktop.send(move || events.post(StoreEvent::DefaultTerminal(None, P::default_terminal_state())));
        }
        let shell_integration = crate::shell_integration::ShellIntegration::start::<P>()?;
        if cfg!(windows) && !capturing() {
            let events = store_events.clone();
            shell_integration.shortcut(None, move |result| events.post(StoreEvent::StartMenuShortcut(None, result)));
        }
        let extension_events = store_events.clone();
        let root = config_path.as_deref().and_then(std::path::Path::parent).map(|path| path.join("extensions"));
        let (extensions, extension_worker) = crate::extensions::Host::start::<P>(root, move |event| extension_events.post(StoreEvent::Extensions(event)))?;
        let handler = Self { sleep_guard: None, geometry_window: None, pending_placement: Default::default(), locked_placement: None, local_hostname: crate::sync::local_hostname(), downloads: P::downloads_dir().unwrap_or_else(std::env::temp_dir), history_jobs, exports: Default::default(), search_requests, extensions, extension_actions: Default::default(), offered_grants: Default::default(), installed_extensions: Default::default(), desktop, launcher_installed, default_terminal: Default::default(), shell_integration, start_menu_shortcut: false, installation: P::installation_state(), installation_quit: false, font_families: None, software_rendering: config.appearance.software_rendering, config, restart_baseline, profiles, sources, scanning_containers: false, profile_files, waker, device: None, windows: HashMap::new(), pane_ids: Arc::new(1.into()), transfer_ids: Arc::new(1.into()), sessions: HashMap::new(), serials: HashMap::new(), scans: Default::default(), notifications: Default::default(), exits, remotes: HashMap::new(), paste_images, file_tx, file_rx, note_tx, note_rx, local_spawns, exit_tx, config_path, config_access, config_startup, startup_config: None, config_watch, config_stamp: None, writes: Default::default(), raw_save_pending: false, secrets, vault_view, vault_access: HashMap::new(), command_routes: Default::default(), foreground: Default::default(), tasks: Default::default(), store_events, store_rx, pending, window_content: Default::default(), first_run, closing_session: false, retry_save: false, retired: Default::default(), final_save: None, session_save: None, restart_revision: Default::default(), session_destination, checkpoint: None, idle_uploads: Default::default(), checkpoint_schedule: Default::default(), applied: Default::default(), window_prefs_dirty: false, crash: None, extension_startup, queries: None, launches: LaunchQueue::default(), waiting_queries: Vec::new(), last_focused: None, recent, recent_folders, jump_list: None, sync, sync_view: Default::default(), sync_requested: None, updates, restarting: false, restart_preparing: false, restart_wait: None };
        if !encrypted {
            handler.scan_extensions(&handler.config);
            handler.update_launcher(&handler.config, None);
            handler.apply_autostart(&handler.config);
        }
        Ok((handler, (worker, extension_worker, local_worker, history_worker, publication, paste_shutdown)))
    }

    fn refresh_profiles(&mut self) {
        let next = self.sources.profiles();
        if next != self.profiles {
            self.profiles.clone_from(&next);
            for state in self.windows.values_mut() {
                state.app.set_detected_profiles(next.clone());
            }
            self.refresh_jump_list();
        }
    }

    fn scan_extensions(&self, config: &Config) {
        if self.extension_startup != crate::crash::ExtensionStartup::Enabled {
            return;
        }
        let language = aster_core::i18n::resolve(&config.appearance.language, &P::ui_language());
        self.extensions.privacy(&config.privacy);
        self.extensions.scan(config.extensions.disabled.clone(), language.into());
    }

    pub fn set_queries(&mut self, queries: std::sync::mpsc::Receiver<aster_platform::instance::Query>) { self.queries = Some(queries); }

    pub fn set_instance(&mut self, requests: Option<aster_platform::instance::LaunchInbox>, delegated_requests: Option<aster_platform::instance::LaunchInbox>, startup: Option<crate::cli::Request>) {
        self.launches.inboxes = requests.into_iter().chain(delegated_requests).collect();
        if self.config_startup == ConfigStartup::Prompt {
            if let Some(request) = startup.as_ref() { self.claim_delegation(&request.command); }
        }
        self.launches.startup = startup;
    }

    fn claim_delegation(&mut self, command: &crate::cli::Command) {
        if let crate::cli::Command::DelegatedConsole { token } = command {
            if let Err(error) = self.local_spawns.claim_delegation::<P>(token) {
                tracing::warn!("console attachment before config unlock: {error}");
            }
        }
    }

    fn request_target(&self) -> Option<WindowId> {
        self.last_focused.filter(|id| self.windows.contains_key(id)).or_else(|| self.windows.keys().min().copied())
    }

    fn control(&mut self, command: crate::cli_control::Control, require_id: bool, reply: &mut Option<InputReply>) -> Result<String, String> {
        use crate::cli_control::Control;
        let id = if let Some((target, tab)) = command.target() {
            let mut candidates = self.windows.iter().filter(|(id, state)| target.window.is_none_or(|w| w == **id) && state.app.cli_target(target.id, tab));
            let (id, _) = candidates.next().ok_or("target not found")?;
            if candidates.next().is_some() { return Err("ambiguous target, use WINDOW:ID".into()); }
            *id
        } else { self.request_target().ok_or("no window is open")? };
        let state = self.windows.get_mut(&id).ok_or("window closed")?;
        let app = &mut state.app;
        let opened = match command {
            Control::Send { target, text, enter, force } => {
                if !app.cli_writable(target.id) || self.sessions.get(&(id, target.id)).is_some_and(|session| !session.accepts_input()) { return Err("pane does not accept input".into()); }
                let mut payload = text.replace("\r\n", "\r").replace('\n', "\r");
                if app.cli_send_policy(target.id, force).ok_or("private input requires --force")? {
                    if !self.sessions.get(&(id, target.id)).is_some_and(|s| s.type_secret(payload, enter)) {
                        return Err("protected input is unavailable for this pane".into());
                    }
                } else {
                    if enter { payload.push('\r'); }
                    let previous = app.take_effects();
                    if !previous.is_empty() { state.queued.push_back((previous, None)); }
                    let ready = self.sessions.contains_key(&(id, target.id)) || self.local_spawns.pending((id, target.id)).is_some();
                    let effects = cli_input(app, target.id, payload, ready)?;
                    state.queued.push_back((effects, reply.take()));
                }
                None
            }
            Control::Focus { target } => {
                if !app.cli_focus(target.id) { return Err("pane not found".into()); }
                state.activate_after_move = true;
                None
            }
            Control::Close { target } => { app.cli_close(target.id); None }
            Control::Split { target, down, profile, command } => Some(app.cli_split(target.id, down, profile.as_deref(), &command).ok_or("cannot split pane with this profile or command")?),
            Control::Rename { target, title } => {
                if title.chars().any(char::is_control) { return Err("invalid tab title".into()); }
                app.cli_tab_label(target.id, &title, false);
                None
            }
            Control::Color { target, color } => {
                if color.as_ref().is_some_and(|s| !crate::cli_control::valid_color(s)) { return Err("invalid tab color".into()); }
                app.cli_tab_label(target.id, color.as_deref().unwrap_or_default(), true);
                None
            }
            Control::Action { id } => {
                app.run(aster_core::keymap::Action::named(&id).ok_or("unknown action id")?);
                None
            }
            Control::Launch { command, cwd } => {
                let pane = launch_pane(app, command, cwd, require_id)?;
                state.activate_after_move = true;
                pane
            }
        };
        self.waker.wake();
        Ok(opened.map(|pane| format!("{id}:{pane}")).unwrap_or_default())
    }

    fn drain_queries(&mut self, window: Option<&Win<P>>) {
        use crate::cli::Query;
        let clean = |text: &str| text.replace(['\n', '\r', '\t'], " ");
        let mut queries = std::mem::take(&mut self.waiting_queries);
        queries.extend(self.queries.iter().flat_map(|rx| rx.try_iter()));
        for message in queries {
            let target = self.request_target().and_then(|id| self.windows.get(&id));
            let query = serde_json::from_str::<Query>(&message.request);
            if self.closing_session || self.installation_quit || self.restarting || self.restart_preparing {
                continue;
            }
            let result = match query {
                Ok(Query::Forward { request, print_id, deadline }) => {
                    use crate::cli::Command;
                    if crate::cli::now_ms() >= deadline || matches!(request.command, Command::InstallationQuit | Command::DelegatedConsole { .. }) {
                        continue;
                    }
                    if request.command != Command::Hidden {
                        let Some(window) = window else {
                            self.waiting_queries.push(message);
                            continue;
                        };
                        if self.config_startup == ConfigStartup::Prompt {
                            let _ = message.reply.send(defer_forward(&mut self.launches.deferred, request, print_id));
                            continue;
                        } else if print_id || matches!(request.command, Command::Profile { .. } | Command::Run { .. }) {
                            let result = self.control(crate::cli_control::Control::Launch { command: request.command, cwd: request.cwd }, print_id, &mut None);
                            if result.is_ok() && !print_id {
                                self.quake_visibility(window, true);
                                window.request_redraw();
                            }
                            let _ = message.reply.send(result.map(|id| if print_id { id } else { String::new() }));
                            continue;
                        } else {
                            self.dispatch_launch(window, request, Some(message));
                            continue;
                        }
                    }
                    Ok(String::new())
                }
                Ok(_) if self.config_startup == ConfigStartup::Prompt => Err("configuration is locked".into()),
                Ok(Query::Control(crate::cli_control::Control::Launch { .. })) if target.is_none() => {
                    self.waiting_queries.push(message);
                    continue;
                }
                Ok(Query::Control(crate::cli_control::Control::Action { id })) if target.is_none() && id == "toggle-window" => {
                    self.launches.startup.get_or_insert(crate::cli::Request { cwd: None, command: crate::cli::Command::Window });
                    Ok(String::new())
                }
                Ok(Query::Control(command)) => {
                    let mut reply = Some(message.reply);
                    let result = self.control(command, true, &mut reply);
                    if let Some(reply) = reply { let _ = reply.send(result); }
                    continue;
                }
                Ok(Query::Recent) => Ok(target.map_or_else(String::new, |s| s.app.cli_recent().into_iter().enumerate()
                    .map(|(i, p)| format!("{}\t{}", i + 1, clean(&p.name))).collect::<Vec<_>>().join("\n"))),
                Ok(query) => {
                    let mut panes: Vec<_> = self.windows.iter().flat_map(|(&w, s)| s.app.cli_panes().into_iter().map(move |p| (w, p))).collect();
                    panes.sort_by_key(|(w, p)| (*w, p.id));
                    let reply = message.reply.clone();
                    let job = std::thread::Builder::new().name("aster-pane-query".into()).spawn(move || {
                        let result = match query {
                            Query::PaneList => Ok(panes.into_iter().map(|(w, p)| format!("{w}:{}\t{w}\t{}\t{}\t{}", p.id, clean(&p.title), clean(&p.profile), clean(&p.folder(crate::process_folder::current::<P>)))).collect::<Vec<_>>().join("\n")),
                            Query::PaneListJson => {
                                let rows: Vec<_> = panes.into_iter().map(|(w, p)| p.json(w, crate::process_folder::current::<P>)).collect();
                                serde_json::to_string(&rows).map_err(|e| e.to_string())
                            }
                            Query::PaneText { window, pane, lines, raw } => {
                                let mut matching = panes.into_iter().filter(|(w, p)| window.is_none_or(|id| id == *w) && p.id == pane);
                                match (matching.next(), matching.next()) {
                                    (Some((_, p)), None) => Ok(if raw { p.raw_text(lines) } else { p.text(lines) }),
                                    (None, _) => Err("pane not found".into()),
                                    _ => Err("ambiguous pane id, use WINDOW:PANE from pane list".into()),
                                }
                            }
                            Query::Recent | Query::Control(_) | Query::Forward { .. } => unreachable!(),
                        };
                        let _ = reply.send(result);
                    });
                    match job { Ok(_) => continue, Err(error) => Err(error.to_string()) }
                }
                Err(e) => Err(e.to_string()),
            };
            let _ = message.reply.send(result);
        }
    }

    fn drain_requests(&mut self, window: &Win<P>) {
        if self.request_target() != Some(window.id()) {
            return;
        }
        if self.launches.collect() == Admission::Quit {
            self.quit_for_installation();
            return;
        }
        self.drain_queries(Some(window));
        if self.closing_session || self.installation_quit || self.restarting || self.restart_preparing { return; }
        let incoming = std::mem::take(&mut self.launches.deferred);
        if self.config_startup == ConfigStartup::Prompt {
            for text in &incoming {
                if let Some(request) = crate::cli::Request::decode(text) { self.claim_delegation(&request.command); }
            }
            self.launches.deferred = incoming;
            return;
        }
        for text in incoming {
            let Some(request) = crate::cli::Request::decode(&text).filter(|r| r.command != crate::cli::Command::Hidden) else { continue };
            self.dispatch_launch(window, request, None);
        }
    }

    fn dispatch_launch(&mut self, window: &Win<P>, request: crate::cli::Request, reply: Option<aster_platform::instance::Query>) {
        if self.windows.get_mut(&window.id()).is_some_and(|s| serve_request(&mut s.app, request)) {
            if let Some(message) = reply { let _ = message.reply.send(Ok(String::new())); }
        } else {
            let dark = self.windows.get(&window.id()).is_none_or(|s| s.app.is_dark());
            let id = self.window_content.add(window.id(), reply.map_or(WindowContent::Default, WindowContent::Forwarded));
            window.open_window_for(id, WindowOptions { frame: self.config.appearance.window_frame, title: "Aster".into(), placement: None, dark, visible: true });
        }
        self.quake_visibility(window, true);
        window.request_redraw();
    }

    fn stop_forwarding(&mut self) {
        self.queries = None;
        self.launches = LaunchQueue::default();
        self.waiting_queries.clear();
        self.window_content.cancel(&mut self.pending);
    }

    fn quit_for_installation(&mut self) {
        self.stop_forwarding();
        if !self.closing_session && !self.windows.is_empty() {
            self.save_session();
        }
        self.closing_session = true;
        self.installation_quit = true;
        self.waker.wake();
    }

    fn save_config(&mut self, text: String, scheme: Option<(&str, Option<&str>)>) {
        if self.raw_save_pending {
            self.apply_config(self.config.clone());
            self.show_config_status(ConfigStatus::Saving);
            return;
        }
        let Ok(mut config) = Config::parse_with(&text, self.config.included.clone()) else { return };
        if self.config.read_only() || config.read_only() { return; }
        config.vault.sealed.clone_from(&self.config.vault.sealed);
        config.vault.encrypt_config = self.config.vault.encrypt_config;
        let base = self.config.clone();
        if let Some((old, new)) = scheme {
            for state in self.windows.values_mut() {
                state.app.replace_pane_scheme(old, new);
            }
        }
        self.apply_config(config.clone());
        if self.config_startup != ConfigStartup::Ready { return; }
        let batch = self.writes.begin();
        if !self.writes.repeating() { self.show_config_status(ConfigStatus::Saving); }
        let events = self.store_events.clone();
        let revision = self.writes.revision;
        let path = self.config_path.clone();
        let access = self.config_access.clone();
        if !self.secrets.save_settings(&mut self.writes, base, move |sealed, base| {
            if let Some(path) = path {
                match batch.save(&access, &path, &mut config, sealed, base) {
                    Ok(()) => {
                        events.post(StoreEvent::ConfigStatus(revision, None, false));
                        return Some((config.vault.sealed, config.vault.remember_minutes));
                    }
                    Err(e) => {
                        tracing::error!("{}: {e}", path.display());
                        events.post(StoreEvent::ConfigStatus(revision, Some(aster_core::i18n::io_error(&e)), crate::config_file::worth_retrying(&e)));
                    }
                }
            } else {
                events.post(StoreEvent::ConfigStatus(revision, Some(aster_core::i18n::t("Config folder unavailable").into()), false));
            }
            Some((sealed.to_owned(), config.vault.remember_minutes))
        }) {
            self.writes.commit(revision, Some(aster_core::i18n::t("The config file could not be read").into()));
            self.show_config_status(self.writes.status());
        }
    }

    fn retry_settings(&mut self) {
        if self.raw_save_pending || !self.writes.pending() && self.writes.unsent.is_none() { return self.reload_config(true); }
        self.save_config(self.config.to_text(), None);
    }

    fn discard_settings(&mut self) {
        if self.raw_save_pending { return; }
        self.writes.discard();
        self.reload_config(true);
    }

    fn unlock_config(&mut self, window: WindowId, request: u64, passphrase: String) {
        if self.config_startup != ConfigStartup::Prompt { return; }
        let path = self.config_path.clone();
        let access = self.config_access.clone();
        let events = self.store_events.clone();
        if !self.secrets.sync_config(move |_| {
            let result = path.ok_or(VaultIssue::ConfigReadFailed).and_then(|path| {
                with_access(&access, |guard| Ok(guard.unlock(&path, &passphrase))).map_err(|_| VaultIssue::ConfigReadFailed)?.map(Box::new)
            });
            events.post(StoreEvent::ConfigOpened(window, request, result));
            None
        }) {
            if let Some(state) = self.windows.get_mut(&window) {
                state.app.config_unlock_error(request, VaultIssue::Unavailable);
            }
        }
    }

    fn protect_config(&mut self, window: WindowId, request: u64, enabled: bool, passphrase: String) {
        let path = self.config_path.clone();
        let access = self.config_access.clone();
        let events = self.store_events.clone();
        if !self.secrets.sync_config(move |sealed| {
            let result = path.ok_or(VaultIssue::SaveFailed).and_then(|path| {
                with_access(&access, |guard| Ok(guard.set_encryption(&path, sealed, &passphrase, enabled))).map_err(|_| VaultIssue::SaveFailed)?
            });
            if result.is_ok() {
                events.post(StoreEvent::ConfigEncryption(enabled));
            }
            events.post(StoreEvent::VaultReply(window, request, result.map(|()| VaultReply::Applied)));
            None
        }) {
            if let Some(state) = self.windows.get_mut(&window) {
                state.app.vault_reply(request, Err(VaultIssue::Unavailable));
            }
        }
    }

    fn take_window_startup(&mut self) -> (Option<WindowState>, Option<crate::cli::Request>) {
        let saved = (!self.pending.is_empty()).then(|| self.pending.remove(0));
        let request = self.launches.startup.take().filter(|r| r.command != crate::cli::Command::Window);
        (saved, request)
    }

    fn reject_open(&mut self, job: crate::window_requests::Request) {
        let source = job.reject(&mut self.pending);
        if let Some(state) = self.windows.get_mut(&source) {
            state.app.pane_move_failed();
            self.waker.wake_window(source);
        }
    }

    fn open_pending_windows(&mut self, window: &Win<P>, dark: bool, visible: bool) {
        for saved in std::mem::take(&mut self.pending) {
            let id = self.window_content.add(window.id(), WindowContent::Restore(Box::new(saved)));
            window.open_window_for(id, WindowOptions { frame: self.config.appearance.window_frame, title: "Aster".into(), placement: None, dark, visible });
        }
    }

    fn finish_config_start(&mut self, window: &Win<P>, config: Option<Config>) {
        if self.config_startup != ConfigStartup::Prompt { return; }
        self.startup_config = None;
        if let Some(config) = config {
            if !config.terminal.recover_tabs && !config.terminal.persistent_sessions && !crate::update::restarted() {
                self.pending = if config.terminal.remember_closed_tabs { closed_only(std::mem::take(&mut self.pending)) } else { Vec::new() };
            }
            if !config.terminal.remember_closed_tabs {
                self.pending = crate::session_store::saved_windows(std::mem::take(&mut self.pending).into_iter(), false);
            }
            if config.terminal.persistent_sessions && !capturing() {
                self.local_spawns.prepare_restore::<P>(&self.pending);
            }
            let sealed = config.vault.sealed.clone();
            let minutes = config.vault.remember_minutes;
            self.show_vault(VaultView { configured: !sealed.is_empty(), ..VaultView::default() });
            self.secrets.sync_config(move |_| Some((sealed, minutes)));
            self.restart_baseline = RestartSettings::from_config(&config);
            for state in self.windows.values_mut() {
                state.app.set_restart_baseline(self.restart_baseline.clone());
            }
            self.apply_config(config);
            self.config_startup = ConfigStartup::Ready;
            self.reload_config(true);
            self.automatic_config_sync();
        } else {
            self.config_startup = ConfigStartup::Skipped;
            self.pending.clear();
            self.recent.clear();
            self.recent_folders.clear();
        }
        let (saved, request) = self.take_window_startup();
        let docked = self.dock_spec().is_some();
        if let Some(state) = self.windows.get_mut(&window.id()) {
            state.app.dismiss_config_unlock();
            state.app.set_recent(self.recent.clone());
            let queued = QueuedLaunch::take(&mut self.waiting_queries, request.as_ref());
            populate_window(&mut state.app, saved, true, request, std::mem::take(&mut self.first_run), queued);
            if !docked && !capturing() && self.config_startup == ConfigStartup::Ready {
                if let Some(saved) = self.locked_placement.take().filter(|_| self.config.window.remember_geometry) {
                    window.restore_placement(saved);
                } else {
                    if let Some((w, h)) = state.app.initial_client_size(&mut state.gfx) { window.set_client_size(w, h); }
                    match self.config.window.start_state {
                        StartState::Normal => {}
                        StartState::Maximized if !window.is_maximized() => window.toggle_maximize(),
                        StartState::FullScreen if !window.is_fullscreen() => window.toggle_fullscreen(),
                        _ => {}
                    }
                }
            }
            let dark = state.app.is_dark();
            window.set_dark(dark);
            self.open_pending_windows(window, dark, true);
            self.apply_window_prefs(window);
            window.request_redraw();
        }
    }

    fn save_raw_config(&mut self, id: WindowId, text: String, expected: Option<String>) {
        let unavailable = if self.raw_save_pending {
            Some(aster_core::i18n::t("Saving configuration…").into())
        } else if self.config.read_only() {
            Some(self.config.read_only_message())
        } else if self.config_path.is_none() {
            Some(aster_core::i18n::t("Config folder unavailable").into())
        } else {
            None
        };
        if let Some(error) = unavailable {
            if let Some(state) = self.windows.get_mut(&id) { state.app.config_editor_failed(error); }
            return;
        }
        let path = self.config_path.clone().unwrap();
        self.writes.begin_raw();
        self.raw_save_pending = self.secrets.sync_config({
            let events = self.store_events.clone();
            let access = self.config_access.clone();
            move |_| match with_access(&access, |guard| guard.save_raw(&path, expected.as_deref(), &text)) {
                Ok(config) => {
                    let vault = (config.vault.sealed.clone(), config.vault.remember_minutes);
                    events.post(StoreEvent::RawConfigSaved(id, Ok((text, Box::new(config)))));
                    Some(vault)
                }
                Err(error) => {
                    events.post(StoreEvent::RawConfigSaved(id, Err(aster_core::i18n::io_error(&error))));
                    None
                }
            }
        });
        if !self.raw_save_pending {
            self.writes.finish_raw(false);
            self.reload_config(true);
            if let Some(state) = self.windows.get_mut(&id) {
                state.app.config_editor_failed(aster_core::i18n::t("The config file could not be read").into());
            }
        }
    }

    pub fn report_config_error(&mut self, error: String) { self.writes.read(ConfigStatus::Unreadable(error)); }

    fn show_config_status(&mut self, status: ConfigStatus) {
        for state in self.windows.values_mut() {
            state.app.set_config_status(status.clone());
        }
    }

    fn admit_restart(&mut self, cause: Restart) -> bool {
        if self.restarting || self.installation_quit { return false; }
        match self.launches.pause() {
            Admission::Ready => true,
            Admission::Quit => { self.quit_for_installation(); false }
            Admission::Pending => {
                self.restart_error(cause, aster_core::settings::restart_pending_launch());
                false
            }
        }
    }

    fn request_restart(&mut self, id: WindowId) {
        if self.restart_preparing || !self.admit_restart(Restart::Settings(id)) { return; }
        let path = self.config_path.clone();
        let expected = RestartSettings::from_config(&self.config);
        let access = self.config_access.clone();
        let events = self.store_events.clone();
        let revision = self.restart_revision.check();
        self.restart_preparing = self.secrets.sync_config(move |_| {
            let result = (|| {
                let path = path.ok_or_else(|| aster_core::i18n::t("Config folder unavailable").to_owned())?;
                let saved = with_access(&access, |guard| guard.load(&path)).map_err(|e| e.to_string())?;
                if RestartSettings::from_config(&saved) != expected {
                    return Err(aster_core::settings::restart_unsaved().into());
                }
                crate::update::running_exe()
            })();
            events.post(StoreEvent::RestartReady(revision, id, result));
            None
        });
        if !self.restart_preparing {
            self.restart_error(Restart::Settings(id), aster_core::settings::restart_unsaved());
        }
    }

    fn apply_config(&mut self, config: Config) {
        if !config.terminal.remember_closed_tabs { self.retired = Default::default(); }
        for s in self.windows.values_mut() {
            if s.app.config() != &config {
                s.app.set_config(config.clone());
            }
        }
        let starting = self.config_startup == ConfigStartup::Prompt;
        if starting || config.extensions.disabled != self.config.extensions.disabled {
            self.scan_extensions(&config);
        } else if config.privacy != self.config.privacy {
            self.extensions.privacy(&config.privacy);
        }
        let explorer = config.system.explorer_menu;
        if (starting && (explorer || cfg!(target_os = "linux"))) || explorer != self.config.system.explorer_menu || (explorer && config.appearance.language != self.config.appearance.language) {
            self.apply_explorer_menu(explorer);
        }
        if starting || config.profiles != self.config.profiles {
            self.update_launcher(&config, None);
        }
        if starting || config.system.autostart != self.config.system.autostart || (config.system.autostart && crate::background_mode(&config) != crate::background_mode(&self.config)) {
            self.apply_autostart(&config);
        }
        if (starting && (config.system.url_scheme || !capturing())) || config.system.url_scheme != self.config.system.url_scheme {
            self.set_url_scheme(config.system.url_scheme);
        }
        if config.appearance != self.config.appearance || config.dock != self.config.dock {
            self.window_prefs_dirty = true;
            self.waker.wake();
        }
        let store_changed = !self.config.sync.same_target(&config.sync);
        if config.ssh.client != self.config.ssh.client {
            if let Some((revision, command)) = self.sources.switch(config.ssh.client) {
                let events = self.store_events.clone();
                if let Err(error) = crate::worker::spawn("aster-ssh-profiles", move || {
                    events.post(StoreEvent::SshProfiles(revision, crate::ssh_profiles::discover::<P>(&command, crate::config_dir::<P>())));
                }) {
                    tracing::warn!("cannot refresh SSH profiles: {error}");
                }
            } else {
                self.refresh_profiles();
            }
        }
        self.config = config;
        if store_changed {
            if let Some((_, cancel)) = &self.sync_requested { cancel.store(true, std::sync::atomic::Ordering::Release); }
            self.sync_view.retarget();
            if self.sync_requested.is_none() { self.sync_view.status = aster_core::sync::Status::Idle; }
            self.show_sync();
        }
        self.refresh_jump_list();
    }

    fn refresh_jump_list(&mut self) {
        if cfg!(windows) && !capturing() {
            let next = aster_core::jump_list::build(&self.config, &self.profiles, &self.recent, &self.recent_folders);
            if self.jump_list.as_ref() != Some(&next) {
                self.shell_integration.jump_list(next.clone());
                self.jump_list = Some(next);
            }
        }
    }

    fn set_url_scheme(&self, enabled: bool) {
        if cfg!(target_os = "linux") {
            self.desktop.registration(move || {
                if !P::set_url_scheme(enabled) { tracing::warn!("could not update the Aster URL scheme"); }
            });
        } else {
            self.shell_integration.url_scheme(enabled);
        }
    }

    fn update_launcher(&self, config: &Config, change: Option<(WindowId, bool)>) {
        if self.launcher_installed.is_none() || std::env::var_os("ASTER_CAPTURE").is_some() {
            return;
        }
        let profiles: Vec<_> = config.profiles.iter().map(|p| p.name.clone()).collect();
        let events = self.store_events.clone();
        self.desktop.launcher(change.is_none(), move || {
            let result = P::update_launcher(&profiles, change.map(|(_, install)| install));
            events.post(StoreEvent::Launcher(change.map(|(id, _)| id), result));
        });
    }

    fn apply_explorer_menu(&self, enabled: bool) {
        if std::env::var_os("ASTER_CAPTURE").is_some() {
            return;
        }
        let label = aster_core::settings::explorer_label();
        if cfg!(windows) {
            self.shell_integration.explorer(label, aster_core::settings::explorer_paste_label(), enabled);
            return;
        }
        self.desktop.send(move || {
            if !P::set_explorer_menu(label, enabled) {
                tracing::warn!("could not update the file manager menu");
            }
        });
    }

    fn apply_autostart(&self, config: &Config) {
        if std::env::var_os("ASTER_CAPTURE").is_some() {
            return;
        }
        let enabled = config.system.autostart;
        let args: &[&str] = if crate::background_mode(config) { &["--hidden"] } else { &[] };
        self.desktop.send(move || {
            if let Err(e) = P::set_autostart(enabled, args) {
                tracing::warn!("autostart: {e}");
            }
        });
    }

    fn reload_config(&mut self, force: bool) {
        if self.config_startup != ConfigStartup::Ready { return; }
        let Some(path) = self.config_path.clone() else { return };
        let events = self.store_events.clone();
        let revision = self.writes.read_revision;
        let previous = self.config_stamp;
        let watch = self.config_watch.clone();
        let access = self.config_access.clone();
        let retry = self.store_events.clone();
        if !self.secrets.reload_config(Box::new(move |_| {
            let stamp = crate::config_file::config_stamp(&path);
            if !force && stamp.is_some() && stamp == previous {
                return None;
            }
            let mut failure = None;
            match with_access(&access, |guard| guard.load_document(&path).inspect_err(|error| failure = Some(guard.read_failure(error)))) {
                Ok((text, config)) => {
                    let includes = crate::config_file::watched_includes(&path, &text);
                    let _ = watch.send(includes);
                    let vault = config.as_ref().ok().map(|config| (config.vault.sealed.clone(), config.vault.remember_minutes));
                    events.post(StoreEvent::Config(revision, stamp, Ok(Some(text)), config.map(Box::new).map_err(ConfigStatus::Unreadable)));
                    vault
                }
                Err(e) => {
                    tracing::error!("could not load {}: {}", path.display(), e.kind());
                    let source = if e.kind() == std::io::ErrorKind::NotFound { Ok(None) } else { Err(()) };
                    events.post(StoreEvent::Config(revision, stamp, source, Err(failure.unwrap_or_else(|| ConfigStatus::Unreadable(aster_core::i18n::io_error(&e))))));
                    None
                }
            }
        }), move || retry.post(StoreEvent::ConfigChanged)) {
            self.writes.read(ConfigStatus::Unreadable(aster_core::i18n::t("The config file could not be read").into()));
            self.show_config_status(self.writes.status());
        }
    }

    fn device(current: &mut Option<Device<P>>, software: bool) -> Result<&Device<P>, aster_platform::PlatformError> {
        crate::graphics_device::current(current, software, P::Renderer::device_lost, P::Renderer::device)
    }

    fn surface_failure(&mut self, window: &Win<P>, error: aster_platform::PlatformError) {
        use aster_core::i18n::t;
        use aster_core::notifications::Notification;
        tracing::error!("renderer: {error}");
        let Some(state) = self.windows.get_mut(&window.id()) else { return };
        state.flow.set_drawable(false);
        if let Some(ms) = state.surface.failed(std::time::Instant::now()) {
            window.set_timer(ms);
        } else {
            window.notify(Notification {
                target: state.app.window_notification_target(), withdrawn: None,
                title: t("Rendering").into(), body: error.localized(), action: t("Try again").into(),
            });
            window.request_attention();
        }
    }

    fn sync_sleep_guard(&mut self) {
        if self.windows.values().any(|s| s.app.needs_awake()) {
            self.sleep_guard.get_or_insert_with(P::inhibit_sleep);
        } else {
            self.sleep_guard = None;
        }
    }

    fn apply(&mut self, window: &Win<P>, mut maintain: bool) {
        let id = window.id();
        loop {
            let Some(state) = self.windows.get_mut(&id) else { return };
            let (mut effects, reply) = state.queued.pop_front().unwrap_or_else(|| (state.app.take_effects(), None));
            if effects.is_empty() && reply.is_none() {
                break;
            }
            if self.windows.len() == 1 && !self.closing_session && effects.iter().any(|e| matches!(e, Effect::Close)) {
                self.closing_session = self.save_session();
            }
            let mut accepted = false;
            for e in effects.drain(..) {
                maintain |= session_effect(&e);
                match e {
                    Effect::Write { pane, origin: Some(origin), bytes } if reply.is_some() => {
                        accepted = self.queue_input(id, pane, Some(origin), crate::session::SessionInput::Keys(bytes));
                    }
                    Effect::StreamPaste { pane, origin, job } if reply.is_some() => {
                        accepted = self.queue_input(id, pane, Some(origin), crate::session::SessionInput::Paste(job));
                    }
                    other => self.effect(window, other),
                }
            }
            recycle_effects(self.windows.get_mut(&id).map(|state| &mut state.app), effects);
            if let Some(reply) = reply {
                let _ = reply.send(if accepted { Ok(String::new()) } else { Err("pane does not accept input".into()) });
            }
            if let Err(failed) = self.foreground.flush(id, P::foreground_children, || {
                let events = self.store_events.clone();
                move |id, answers| events.post(StoreEvent::ForegroundChildren(id, answers))
            }) {
                if let Some(s) = self.windows.get_mut(&id) {
                    crate::foreground_probe::deliver(Err(failed), |batch| s.app.foreground_children_ready(batch));
                }
            }
        }
        if let Some(state) = self.windows.get_mut(&id) {
            if let Some(pane) = state.preview.filter(|&pane| state.app.files_page().is_none_or(|page| page.pane != pane)) {
                if let Some(remote) = self.remotes.get_mut(&(id, pane)) { remote.cancel_preview(); }
                state.preview = None;
            }
            state.views.retain(|pane| state.app.terminal(pane).is_some());
            if maintain { state.output.retain(|pane, _| state.app.terminal(*pane).is_some()); }
            if !state.app.animations() {
                state.quake.advance(window, false, state.app.clock());
            }
            let drawable = window.can_draw() && state.surface.ready();
            state.flow.set_drawable(drawable);
            if !drawable { self.idle_uploads.hidden(id, &mut state.gfx.uploads); }
            if state.app.needs_redraw() && drawable {
                window.request_redraw();
            }
        }
        if maintain { self.sync_sleep_guard(); }
        if self.config.terminal.persistent_sessions { self.checkpoint_schedule.request(); }
    }

    fn export(&mut self, id: WindowId, pane: PaneId, save: impl FnOnce(&State<P>, aster_core::app::Shared, aster_core::app::Wake)) {
        let Some(state) = self.windows.get_mut(&id) else { return };
        let Some(terminal) = state.app.terminal(pane).cloned() else { return };
        if !self.exports.start(pane, state.flow.completion(), |wake| save(state, terminal, wake)) {
            state.app.extension_action(aster_core::extensions::Action::Notify(aster_core::i18n::t("Please wait…").into()));
        }
    }

    fn config_dir(&self) -> Option<PathBuf> {
        self.config_path.as_deref().and_then(Path::parent).map(ToOwned::to_owned)
    }

    fn queue_input(&mut self, id: WindowId, pane: PaneId, origin: Option<PaneId>, input: crate::session::SessionInput) -> bool {
        if let Some(session) = self.sessions.get(&(id, pane)) { return session.input(input); }
        let Some(pending) = self.local_spawns.pending((id, pane)) else { return false };
        pending.push(origin, input);
        true
    }

    fn spawn(&mut self, id: WindowId, pane: PaneId, launch: aster_core::app::Launch, terminal: aster_core::app::Shared, reconnecting: bool) {
        let kind = launch.kind();
        let local = kind == ProfileKind::Local && launch.stream.is_none() && launch.delegation.is_none();
        terminal.lock().set_image_source(P::read_graphics_file, P::foreground_child, self.local_hostname.clone(), local, &launch.command);
        match kind {
            ProfileKind::Serial => {
                match crate::serial::Serial::new(launch.serial.as_deref().unwrap_or_default(), launch.stream) {
                    Ok(serial) => {
                        self.serials.insert((id, pane), serial);
                        self.start_serial(id, pane, terminal);
                    }
                    Err(error) => {
                        if let Some(state) = self.windows.get_mut(&id) {
                            state.app.spawn_failed(pane, &error);
                        }
                    }
                }
            }
            ProfileKind::Socket => {
                let connected = clear_on_connect(&terminal, launch.clear_after_connect == Some(true), self.waker.clone());
                let events = self.store_events.clone();
                let notice = crate::session::ConnectionNotice::default();
                let pending = notice.clone();
                let connected = move || { connected(); pending.connected(); events.post(StoreEvent::StreamConnected(id, pane)); };
                let stream = match crate::stream::Prepared::new(launch.stream.as_ref()) {
                    Ok(stream) => stream,
                    Err(error) => {
                        if let Some(state) = self.windows.get_mut(&id) { state.app.spawn_failed(pane, &error.to_string()); }
                        return;
                    }
                };
                let spawned = crate::net::connect(launch.socket.as_deref().unwrap_or_default(), launch.cols, launch.rows, launch.env.get("TERM").map(String::as_str), launch.stream.as_ref(), connected);
                let start = self.session_start(id, pane);
                if let Some(mut session) = self.try_session(start, stream.wrap(spawned), terminal, false) {
                    session.connection = Some(notice);
                    self.sessions.insert((id, pane), session);
                }
            }
            ProfileKind::Ssh if self.config.ssh.client == SshClient::Native || launch.ssh_options.as_ref().and_then(|o| o.files_only) == Some(true) => {
                let destination = launch.ssh.unwrap_or_default();
                let profile = launch.ssh_options.map(|o| *o).unwrap_or_default();
                let jump_profiles = if matches!(profile.proxy, Some(aster_core::profile::SshProxy::Jump { .. })) {
                    let profiles = self.windows.get(&id).map_or(&[][..], |state| state.app.profiles());
                    Arc::new(profiles.iter().filter(|p| p.ssh.is_some()).filter_map(|p| {
                        let p = aster_core::profile::effective(p, &self.config);
                        Some((p.id, (p.ssh?, p.ssh_options.unwrap_or_default())))
                    }).collect())
                } else { Default::default() };
                let profile_id = self.windows.get(&id).and_then(|s| s.app.pane_profile_id(pane)).unwrap_or(&destination).to_owned();
                let (lease, cancel) = crossbeam_channel::bounded(0);
                let events = self.store_events.clone();
                let lifetime = cancel.clone();
                let secrets = WindowSecrets::new(self.secrets.clone(), move |issue, reply| {
                    events.post(StoreEvent::VaultAccess(id, AccessPrompt { issue, reply, session: Some((pane, lifetime.clone())) }));
                }).until_closed(cancel);
                let options = crate::remote::Options {
                    profile_id, profile, jump_profiles,
                    cwd: launch.cwd,
                    clear_after_connect: launch.clear_after_connect.unwrap_or(self.config.ssh.clear_after_connect && !reconnecting),
                    x11_display: self.config.ssh.x11_display.clone(),
                    share: self.config.ssh.share_connections,
                    forward_agent: self.config.ssh.forward_agent,
                    verify_host_keys: self.config.ssh.verify_host_keys,
                    windows_agent: self.config.ssh.windows_agent,
                    agent_pipe: self.config.ssh.agent_pipe.clone(),
                    remember: self.config.ssh.remember_passwords,
                    secrets: Arc::new(secrets),
                };
                let (stream, worker) = match crate::remote::prepare(launch.stream.as_ref(), pane) {
                    Ok(workers) => workers,
                    Err(error) => {
                        if let Some(state) = self.windows.get_mut(&id) { state.app.spawn_failed(pane, &error.to_string()); }
                        return;
                    }
                };
                let remote = crate::remote::connect::<P>(&destination, launch.cols, launch.rows, launch.env.get("TERM").map(String::as_str), P::home_dir(), options);
                let (tx, waker) = (self.file_tx.clone(), self.waker.clone());
                let session_input = remote.control.input.clone();
                let mut start = self.session_start(id, pane);
                let (exit, exits) = crossbeam_channel::bounded(1);
                start.exits = exit;
                let mut pending = crate::remote::Pending::default();
                let owner = Arc::new(std::sync::atomic::AtomicU64::new(id));
                let current = owner.clone();
                worker.run(move || crate::remote::forward(remote.files, remote.events, exits, remote.tickets, |update| {
                    let Some(delivery) = pending.enqueue(update) else { return true };
                    let window = current.load(std::sync::atomic::Ordering::Acquire);
                    if tx.send((window, pane, session_input.clone(), delivery)).is_err() { return false; }
                    waker.wake_window(window);
                    true
                }));
                if let Some(mut session) = self.try_session(start, stream.wrap(remote.spawned), terminal, false) {
                    self.remotes.insert((id, pane), remote.control);
                    session.file_owner = Some(owner);
                    session.access_lease = Some(lease);
                    self.sessions.insert((id, pane), session);
                }
            }
            ProfileKind::Ssh | ProfileKind::Local | ProfileKind::Layout => {
                let clear = launch.delegation.is_none() && launch.ssh.is_none() && launch.clear_after_connect == Some(true);
                let hosted = launch.delegation.is_none() && !launch.private && self.config.terminal.persistent_sessions && launch.local_environment.is_some() && !launch.elevated && !capturing();
                let managed = self.windows.get_mut(&id).and_then(|state| state.app.take_managed_resume(pane));
                let app = self.windows.get(&id).map(|state| &state.app);
                if let Some(error) = app.and_then(|app| app.system_ssh_proxy_error(pane)) {
                    if let Some(state) = self.windows.get_mut(&id) {
                        state.app.spawn_failed(pane, error);
                    }
                    return;
                }
                let previous = app.and_then(|app| app.pane_host_id(pane));
                let profile_id = app.and_then(|app| app.pane_profile_id(pane)).map(str::to_owned);
                let title = app.and_then(|app| app.pane_profile_name(pane)).unwrap_or(&launch.command).to_owned();
                let req = SpawnRequest {
                    system_console: !self.config.terminal.bundled_console,
                    command: launch.command,
                    args: launch.args,
                    cwd: launch.cwd.map(PathBuf::from),
                    env: launch.env.into_iter().collect(),
                    local_environment: launch.local_environment,
                    cols: launch.cols,
                    rows: launch.rows,
                };
                let request = crate::local_spawn::Request { key: (id, pane), request: req, terminal, delegation: launch.delegation, stream: launch.stream, elevated: launch.elevated, clear, hosted, previous, title, profile_id, managed };
                let waker = self.waker.clone();
                if let Err(error) = self.local_spawns.launch::<P>(request, move || waker.wake()) {
                    tracing::error!("local spawn worker: {error}");
                    if let Some(s) = self.windows.get_mut(&id) {
                        s.app.spawn_failed(pane, &error.to_string());
                    }
                }
            }
        }
    }

    fn effect(&mut self, window: &Win<P>, effect: Effect) {
        let id = window.id();
        match effect {
            Effect::Spawn { pane, launch, terminal, reconnecting } => self.spawn(id, pane, launch, terminal, reconnecting),
            Effect::ProjectCommands(request_id, request) => {
                self.store_events.request("aster-project-commands", request,
                    move |request| StoreEvent::ProjectCommands(id, request_id, crate::project_commands::load::<P>(request)),
                    |_, error| StoreEvent::ProjectCommands(id, request_id, Err(error)));
            }
            Effect::AppendHistory(entry) => {
                if let Err(error) = self.history_jobs.send(crate::command_history::Job::Append(id, entry)) {
                    if let Some(state) = self.windows.get_mut(&id) { state.app.command_history_error(&error.to_string()); }
                }
            }
            Effect::ReadHistory(request) => {
                if let Err(error) = self.history_jobs.send(crate::command_history::Job::Read(id, request)) {
                    if let Some(state) = self.windows.get_mut(&id) { state.app.history_loaded(request, Err(error.to_string())); }
                }
            }
            Effect::DiscardPendingInput(pane) => self.local_spawns.discard_input(pane),
            Effect::StreamPaste { pane, origin, job } => {
                if self.serials.get(&(id, pane)).is_none_or(|s| matches!(s.keys(&[]), crate::serial::KeysAction::Write)) {
                    let input = crate::session::SessionInput::Paste(job);
                    self.queue_input(id, pane, Some(origin), input);
                }
            }
            Effect::Write { pane, origin, bytes } => {
                use crate::serial::KeysAction;
                match self.serials.get(&(id, pane)).map(|s| s.keys(&bytes)) {
                    Some(KeysAction::Reconnect) => {
                        if let Some(state) = self.windows.get_mut(&id) { state.app.serial_reconnecting(pane); }
                        if let Some(terminal) = self.windows.get(&id).and_then(|s| s.app.terminal(pane)).cloned() {
                            self.start_serial(id, pane, terminal);
                        }
                    }
                    Some(KeysAction::Close) => {
                        if let Some(s) = self.windows.get_mut(&id) {
                            s.app.close_pane(pane);
                        }
                    }
                    Some(KeysAction::Ignore) => {}
                    Some(KeysAction::Write) | None => {
                        self.queue_input(id, pane, origin, crate::session::SessionInput::Keys(bytes));
                    }
                }
            }
            Effect::RefreshContainers => {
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
            Effect::ListSerialPorts(pane) => {
                let scan = self.scans.start((id, pane));
                let events = self.store_events.clone();
                let job = std::thread::Builder::new().name("aster-serial-ports".into()).spawn(move || {
                    events.post(serial_scan_result(id, pane, scan, crate::serial::ports()));
                });
                if let Err(e) = job { self.store_events.post(StoreEvent::SerialPorts(id, pane, scan, Err(e))); }
            }
            Effect::SerialControl { pane, control } => {
                if let Some(command) = self.serials.get_mut(&(id, pane)).and_then(|serial| serial.control(control)) {
                    if let Some(session) = self.sessions.get(&(id, pane)) { session.serial_control(command); }
                }
            }
            Effect::Resize { pane, cols, rows } => {
                if let Some(s) = self.sessions.get(&(id, pane)) {
                    s.pty.resize(cols, rows);
                } else if let Some(pending) = self.local_spawns.pending((id, pane)) {
                    pending.size = Some((cols, rows));
                }
            }
            Effect::Kill { pane, host_id } => {
                self.local_spawns.take_pending((id, pane));
                self.serials.remove(&(id, pane));
                self.remotes.remove(&(id, pane));
                self.stop_session(id, pane, host_id, false);
            }
            Effect::SetPrimarySelection(text) => window.set_primary_selection(&text),
            Effect::RequestPrimaryPaste(target) => {
                let Some(target) = self.windows.get_mut(&id).and_then(|s| s.app.bind_paste(Some(target))) else { return };
                if let Some(text) = window.primary_selection_text(target) {
                    if let Some(state) = self.windows.get_mut(&window.id()) { state.app.on_event(target.event(text)); }
                }
            }
            Effect::SetClipboard(text) => window.set_clipboard_text(&text),
            Effect::SetClipboardHtml { text, html } => window.set_clipboard_html(&text, &html),
            Effect::SessionLog(pane, job) => {
                if let Some(session) = self.sessions.get(&(id, pane)) { session.set_log(job); }
            }
            Effect::LogMask(patterns) => {
                for ((window, _), session) in &self.sessions {
                    if *window == id { session.log_mask(patterns.clone()); }
                }
            }
            Effect::ExportBuffer { pane, text, archive, patterns } => self.export(id, pane, |_, terminal, wake| {
                crate::session::OutputFile::buffer(text, archive, patterns).save(pane, P::downloads_dir, terminal, wake);
            }),
            Effect::SaveState { pane, text } => self.export(id, pane, |_, terminal, wake| {
                crate::session::OutputFile::State(text).save(pane, P::downloads_dir, terminal, wake);
            }),
            Effect::ExportInspection { source, viewer } => self.export(id, source, |state, terminal, wake| {
                if let Some(viewer) = state.app.terminal(viewer) {
                    crate::session::export_inspection(source, P::downloads_dir, terminal, viewer.clone(), wake, state.app.output_patterns());
                }
            }),
            Effect::CopyRawOutput(pane) => {
                if let Some((raw, mask)) = self.windows.get(&id).and_then(|s| Some((s.output.get(&pane)?, s.app.output_patterns()))) {
                    let mut data = raw.snapshot();
                    if let Some(mask) = mask { mask.mask_bytes(&mut data); }
                    window.set_clipboard_text(&aster_core::debug_output::escape(&data));
                }
            }
            Effect::RequestTargetedPaste(target) => self.request_paste(window, target),
            Effect::ListFontFaces(family) => {
                self.store_events.request("aster-font-faces", family, move |family| {
                    let faces = P::font_faces(&family);
                    StoreEvent::FontFaces(id, family, Ok(faces))
                }, |family, error| StoreEvent::FontFaces(id, family, Err(error)));
            }
            Effect::LoadDebug { source, size, options } => {
                let events = self.store_events.clone();
                let result = std::thread::Builder::new().name("aster-debug-replay".into()).spawn(move || {
                    events.post(StoreEvent::DebugViewer(id, crate::session::load_debug_view(source, size, options).map_err(|e| e.to_string())));
                });
                if let Err(error) = result { self.store_events.post(StoreEvent::DebugViewer(id, Err(error.to_string()))); }
            }
            Effect::SaveOutput { pane } => self.export(id, pane, |state, terminal, wake| {
                state.output.get(&pane).cloned().unwrap_or_default().save(pane, P::downloads_dir, terminal, wake, state.app.output_patterns());
            }),
            Effect::SaveFixture { pane } => self.export(id, pane, |state, terminal, wake| {
                crate::session::save_fixture(pane, P::downloads_dir, terminal, wake, state.app.output_patterns());
            }),
            Effect::RequestVaultPaste(input) => self.request_paste(window, PasteTarget::Vault(input)),
            Effect::RequestConfigPaste(request) => self.request_paste(window, PasteTarget::ConfigEditor(request)),
            Effect::SaveSchemeChange { text, old, new } => self.save_config(text, Some((&old, new.as_deref()))),
            Effect::SaveConfig(text) => {
                self.save_config(text, None);
                if self.windows.keys().min() == Some(&id) {
                    self.apply_window_prefs(window);
                }
            }
            Effect::RetrySettings => self.retry_settings(),
            Effect::DiscardSettings => self.discard_settings(),
            Effect::SaveRawConfig { text, expected } => self.save_raw_config(id, text, expected),
            Effect::SetSyncToken { url, token } => {
                self.store_events.request("aster-sync-token", url, move |url| {
                    let result = crate::https_sync::set_token::<P>(&url, token).map_err(|issue| issue.message());
                    StoreEvent::SyncToken(id, url, result)
                }, |url, error| StoreEvent::SyncToken(id, url, Err(error)));
            }
            Effect::ConfigSync(operation) => self.request_config_sync(operation),
            Effect::Restart => self.request_restart(id),
            Effect::Open(target) => self.store_events.open::<P>(id, &target),
            Effect::CrashSafeMode(safe) => {
                if self.extension_startup != crate::crash::ExtensionStartup::AwaitingAnswer { return; }
                self.extension_startup = self.extension_startup.answer(safe);
                if safe {
                    crate::SAFE_MODE.store(true, std::sync::atomic::Ordering::Relaxed);
                    if let Some(s) = self.windows.get_mut(&id) { s.app.notify_safe_mode(); }
                } else if self.config_startup != ConfigStartup::Prompt { self.scan_extensions(&self.config); }
            }
            Effect::WindowFrame(frame) => window.set_frame(frame),
            Effect::FindFile(work) => {
                let events = self.store_events.clone();
                self.store_events.file_search(id, work, move |work| crate::file_finder::run::<P>(work, |update| events.post(StoreEvent::FileSearch(id, update))));
            }
            Effect::LocalSessionInfo(pane) => {
                let events = self.store_events.clone();
                let job = std::thread::Builder::new().name("aster-session-info".into()).spawn(move || {
                    events.post(StoreEvent::LocalSessionInfo(id, pane, P::session_info().map_err(|e| e.to_string())));
                });
                if let Err(e) = job { self.store_events.post(StoreEvent::LocalSessionInfo(id, pane, Err(e.to_string()))); }
            }
            Effect::CopyCrashReport(path) => {
                let events = self.store_events.clone();
                let job = std::thread::Builder::new().name("aster-crash-report".into()).spawn(move || {
                    events.post(StoreEvent::CrashClipboard(id, std::fs::read_to_string(path).map_err(|e| e.to_string())));
                });
                if let Err(e) = job { if let Some(s) = self.windows.get_mut(&id) { s.app.crash_clipboard(Err(e.to_string())); } }
            }
            Effect::ManagedSessions { request, kill } => {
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
            Effect::ReadArchive { pane, request, line, snapshot } => {
                let events = self.store_events.clone();
                if let Some(state) = self.windows.get_mut(&id) {
                    state.archive.submit(snapshot, line, move |result| events.post(StoreEvent::ArchiveLine(id, pane, request, line, result)));
                }
            }
            Effect::ReadGit { pane, version, job } => {
                let Some(state) = self.windows.get_mut(&id).filter(|state| state.app.terminal(pane).is_some()) else { return };
                let closed = state.views.start(pane);
                self.store_events.request("aster-git-diff", job,
                    move |job| StoreEvent::GitDiff(id, pane, version, crate::git_diff::run::<P>(job, closed).map_err(|e| e.message())),
                    |_, error| StoreEvent::GitDiff(id, pane, version, Err(error)));
            }
            Effect::ViewFile { path, target } => {
                let origin = self.windows.get(&id).and_then(|s| s.app.block_origin());
                let reply = move |path, result| StoreEvent::FileViewer(id, aster_core::file_viewer::Source::Local(path), result, None, target, origin);
                self.store_events.request("aster-file-viewer", path, move |path| {
                    let result = crate::file_viewer::local(&path).map_err(|e| e.message());
                    reply(path, result)
                }, |path, error| reply(path, Err(error)));
            }
            Effect::OpenOutputPath { viewer, target, reported_cwd, initial_cwd, pid, editor } => {
                let origin = self.windows.get(&id).and_then(|s| s.app.block_origin());
                let events = self.store_events.clone();
                aster_platform::open_queue::launch(move || {
                    let cwd = reported_cwd.filter(|cwd| std::path::Path::new(cwd).is_absolute())
                        .or_else(|| pid.and_then(crate::process_folder::current::<P>))
                        .or(initial_cwd);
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
            Effect::SearchSessions(request) => {
                self.search_requests.send(id, SearchWork::Sessions(request));
            }
            Effect::SearchPane(request) => {
                self.search_requests.send(id, SearchWork::Pane(request));
            }
            Effect::RecentProfiles(recent) => {
                for s in self.windows.values_mut() {
                    s.app.set_recent(recent.clone());
                }
                self.recent = recent;
                self.refresh_jump_list();
            }
            Effect::OpenConfigFile => {
                if let Some(path) = &self.config_path {
                    self.store_events.open::<P>(id, &path.to_string_lossy());
                }
            }
            Effect::StartMenuShortcut(create) => {
                let events = self.store_events.clone();
                self.shell_integration.shortcut(Some(create), move |result| events.post(StoreEvent::StartMenuShortcut(Some(id), result)));
            }
            Effect::InstallForUser => {
                let events = self.store_events.clone();
                self.desktop.send(move || {
                    if let Err(error) = P::start_user_install() {
                        events.post(StoreEvent::InstallationError(id, error));
                    }
                });
            }
            Effect::DefaultTerminal(enabled) => {
                let events = self.store_events.clone();
                self.desktop.send(move || events.post(StoreEvent::DefaultTerminal(Some(id), P::set_default_terminal(enabled))));
            }
            Effect::RevealConfigFile => {
                if let Some(path) = self.config_path.clone() {
                    if let Err(error) = std::thread::Builder::new().name("aster-reveal-config".into()).spawn(move || P::reveal_file(&path)) {
                        tracing::error!("reveal config file: {error}");
                    }
                }
            }
            Effect::RevealFile(path) => self.desktop.send(move || P::reveal_file(&path)),
            Effect::TerminalImport { id: request_id, request } => {
                let events = self.store_events.clone();
                let job = std::thread::Builder::new().name("aster-terminal-import".into()).spawn(move || {
                    events.post(StoreEvent::TerminalImport(id, request_id, crate::terminal_import::read::<P>(request)));
                });
                if let Err(e) = job { self.store_events.post(StoreEvent::TerminalImport(id, request_id, Err(e.to_string()))); }
            }
            Effect::ReadSchemeFiles { paths } => {
                let folder = self.config_path.as_deref().and_then(|p| p.parent()).map(|dir| dir.join("schemes"));
                let events = self.store_events.clone();
                let spawned = std::thread::Builder::new().name("aster-schemes".into()).spawn(move || {
                    let files = crate::scheme_files::read(paths, folder.as_deref(), |dir| events.open::<P>(id, &dir.to_string_lossy()));
                    events.post(StoreEvent::SchemeFiles(id, files));
                });
                if let Err(error) = spawned {
                    tracing::error!("scheme import: {error}");
                }
            }
            Effect::OpenText { name, text } => {
                let safe: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')).collect();
                let name = if safe.is_empty() { "export.txt".to_owned() } else { safe };
                self.store_events.export(id, self.config_dir(), "aster-export", name, move |dir, name| {
                    crate::export_file::create(&dir.join("exports"), name, |file| file.write_all(text.as_bytes()))
                });
            }
            Effect::DiagnosticsReport => {
                let memory = self.windows.get(&id).and_then(|w| w.app.focused_terminal()).map_or(0, |t| t.lock().image_memory());
                let marks = self.windows.get(&id).and_then(|w| w.app.active_ssh_marks());
                self.store_events.export(id, self.config_dir(), "aster-diagnostics", "diagnostics.txt".into(), move |dir, name| {
                    let (mut report, _) = crate::doctor::report::<P>();
                    report.push_str(&format!("\nActive pane image memory: {memory} bytes\n"));
                    if let Some(marks) = marks { report.push_str(if marks { "\nSSH shell marks: seen\n" } else { "\nSSH shell marks: not seen\n" }); }
                    let path = dir.join(name);
                    std::fs::write(&path, report).map(|()| path)
                });
            }
            Effect::OpenLog | Effect::OpenConfigFolder => {
                if let Some(dir) = self.config_path.as_deref().and_then(|p| p.parent()) {
                    self.store_events.open::<P>(id, &dir.to_string_lossy());
                }
            }
            Effect::CheckConfigFile => self.reload_config(true),
            Effect::ApplicationsMenu(install) => self.update_launcher(&self.config, Some((id, install))),
            Effect::ShowDefaultConfig => {
                if let Some(dir) = self.config_path.as_deref().and_then(|p| p.parent()).map(ToOwned::to_owned) {
                    let events = self.store_events.clone();
                    if !self.secrets.sync_config(move |_| {
                        events.post(StoreEvent::DefaultConfig(id, crate::config_file::write_defaults(&dir)));
                        None
                    }) {
                        self.store_events.post(StoreEvent::DefaultConfig(id, Err(std::io::ErrorKind::WouldBlock.into())));
                    }
                }
            }
            Effect::Title(t) => window.set_title(&t),
            Effect::Cursor(c) => window.set_cursor(c),
            Effect::MoveWindow => window.begin_move(),
            Effect::Minimize => window.minimize(),
            Effect::Quit => window.request_quit(),
            Effect::ToggleWindow => self.toggle_window(window),
            Effect::ToggleMaximize => window.toggle_maximize(),
            Effect::ToggleFullscreen => {
                window.toggle_fullscreen();
                if let Some(s) = self.windows.get_mut(&id) {
                    s.app.set_fullscreen(window.is_fullscreen());
                }
            }
            Effect::Progress(progress) => window.set_progress(progress),
            Effect::Close => self.close_window(window),
            Effect::SaveAllWindowsSnapshot(name) => {
                let Some(state) = self.windows.get(&id) else { return };
                let mut others: Vec<_> = self.windows.iter().filter(|(other, _)| **other != id).collect();
                others.sort_unstable_by_key(|(id, _)| **id);
                let (config, snapshot) = state.app.build_window_snapshot(&name, Some(others.into_iter().map(|(_, s)| &s.app).collect()));
                if let Some(state) = self.windows.get_mut(&id) { state.app.store_snapshot(config, snapshot); }
            }
            Effect::NewWindow | Effect::NewProfileWindow(_) | Effect::OpenSnapshotWindow(..) => {
                let content = match effect {
                    Effect::NewProfileWindow(profile) => WindowContent::Profile(profile),
                    Effect::OpenSnapshotWindow(name, window) => WindowContent::Snapshot(name, window),
                    _ => WindowContent::Default,
                };
                let request = self.window_content.add(id, content);
                window.open_window_for(request, WindowOptions { frame: self.config.appearance.window_frame, title: "Aster".into(), placement: None, dark: self.windows.get(&id).is_none_or(|s| s.app.is_dark()), visible: true });
            }
            Effect::Timer(ms) => {
                if let Some(s) = self.windows.get_mut(&id) {
                    let ms = if s.quake.target().is_some() { ms.min(crate::quake::FRAME_MS) } else { ms };
                    window.set_timer(s.surface.schedule(std::time::Instant::now(), ms));
                }
            }
            Effect::Attention => window.request_attention(),
            Effect::Notify(notification) => {
                self.notifications.register(&notification);
                window.notify(notification);
            }
            Effect::WithdrawNotification(ticket) => window.withdraw_notification(ticket),
            Effect::ForegroundChild { request, pid } => self.foreground.push(request, pid),
            Effect::ProbeCommand { request, pids } => {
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
            Effect::CheckSecret { pane, key } => {
                if self.config.vault.remember_minutes == 0 && self.vault_view.configured {
                    if let Some(state) = self.windows.get_mut(&id) {
                        state.app.secret_known(pane, self.vault_view.entries.iter().any(|entry| entry.key == key));
                    }
                } else if let Some(prompt) = self.windows.get(&id).and_then(|s| s.app.password_prompt(pane)) {
                    let line = prompt.line;
                    let events = self.store_events.clone();
                    self.secrets.read(key.clone(), move |secret| events.post(StoreEvent::Known { window: id, pane, key, line, known: secret.is_some() }));
                }
            }
            Effect::TypeSecret { pane, entry, enter, request } => {
                if let Some(session) = self.sessions.get(&(id, pane)).map(Session::id) {
                    let events = self.store_events.clone();
                    self.window_secrets(id).use_secret(SecretUse::ReadEntry(entry), move |result| {
                        events.post(StoreEvent::TypeSecret { window: id, pane, session, request, enter, result });
                    });
                } else if let Some(state) = self.windows.get_mut(&id) {
                    state.app.accept_type_secret(pane, request);
                    state.app.secret_input_error(None);
                }
            }
            Effect::FillSecret { pane, key } => {
                if let Some(request) = self.windows.get(&id).and_then(|s| s.app.pending_secret_fill(pane)) {
                    let events = self.store_events.clone();
                    let session = self.sessions.get(&(id, pane)).map(Session::id);
                    self.window_secrets(id).use_secret(SecretUse::Read(key.clone()), move |result| {
                        events.post(StoreEvent::Fill { window: id, pane, session, key, request, result });
                    });
                }
            }
            Effect::SaveSecret { key, value } => {
                self.window_secrets(id).use_secret(SecretUse::Write(key, Some(value.into())), self.store_events.save_reply(id));
            }
            Effect::SshPassword { request, destination, options, value } => self.update_ssh_password(id, request, destination, options, value),
            Effect::BrowseSshKeys { request, directory, import } => self.browse_ssh_keys(id, request, directory, import),
            Effect::SshInteractive { pane, answer } => {
                if let Some(remote) = self.remotes.get(&(id, pane)) {
                    let message = if answer.answers.is_none() { aster_ssh::console::Input::Close } else { aster_ssh::console::Input::Interactive(answer) };
                    let _ = remote.input.send(message);
                }
            }
            Effect::RemoteShell { pane, command } => {
                let owner = self.pane_owner(id, pane);
                if !self.remotes.get(&(owner, pane)).is_some_and(|remote| remote.input.send(aster_ssh::console::Input::RemoteShell(command)).is_ok()) {
                    if let Some(w) = self.windows.get_mut(&id) { w.app.remote_shell_unavailable(); }
                }
            }
            Effect::SshHostKey { pane, answer } => {
                if let Some(remote) = self.remotes.get(&(id, pane)) {
                    let _ = remote.input.send(aster_ssh::console::Input::HostKey(answer));
                }
            }
            Effect::ListPaneWindows(pane) => {
                let mut rows: Vec<_> = self.windows.iter().filter(|(other, _)| **other != id)
                    .map(|(&other, state)| (other, state.app.active_title())).collect();
                rows.sort_by_key(|r| r.0);
                if let Some(source) = self.windows.get_mut(&id) { source.app.pane_windows(pane, rows); }
            }
            Effect::MovePaneWindow { pane, target: Some(target), .. } => {
                if !self.move_window_pane(id, target, pane) { if let Some(s) = self.windows.get_mut(&id) { s.app.pane_move_failed(); } }
            }
            Effect::MovePaneWindow { pane, point, target: None } => {
                let placement = point.and_then(|(dx, dy)| window.screen_position().map(|(x, y)| aster_platform::Placement {
                    x: x.saturating_add(dx), y: y.saturating_add(dy), maximized: false, ..window.placement()
                }));
                let request = self.window_content.add(id, WindowContent::Pane(id, pane));
                window.open_window_for(request, WindowOptions { frame: self.config.appearance.window_frame, title: "Aster".into(), placement, dark: window.is_dark_mode(), visible: true });
            }
            Effect::WorkspaceRoot(pane, dir) => {
                self.store_events.request("aster-workspace-root", dir, move |dir| {
                    let root = crate::git_info::root::<P>(&dir);
                    StoreEvent::WorkspaceRoot(id, pane, dir, root)
                }, |dir, _| StoreEvent::WorkspaceRoot(id, pane, dir, None));
            }
            Effect::ApplyEnvSet { pane, generation, shell, set } => {
                let secrets = self.window_secrets(id);
                self.store_events.request("aster-env-set", set,
                    move |set| StoreEvent::EnvSet(id, pane, generation, crate::environment_set::prepare::<P>(shell, set, secrets)),
                    |_, _| StoreEvent::EnvSet(id, pane, generation, None));
            }
            Effect::LayoutWorktree(work) => {
                self.store_events.request("aster-layout-worktree", work, move |work| {
                    let result = crate::git_info::worktree::<P>(&work.folder, &work.branch);
                    StoreEvent::LayoutWorktree(id, work, result)
                }, |work, error| StoreEvent::LayoutWorktree(id, work, Err(error)));
            }
            Effect::FindExecutable { pane, generation, seq, word } => {
                self.tasks.suggestions.submit(crate::latest::Job { window: id, pane, request: seq, data: (generation, word) });
                self.start_suggestion();
            }
            Effect::GitStatus { pane, dir, request } => {
                self.tasks.status.submit(crate::latest::Job { window: id, pane, request, data: dir });
                self.start_status_checks();
            }
            Effect::SshForward { pane, command } => {
                if let Some(remote) = self.remotes.get(&(id, pane)) {
                    let _ = remote.input.send(aster_ssh::console::Input::Forward(command));
                }
            }
            Effect::ImportSshIdentity { request, path } => {
                let events = self.store_events.clone();
                let Some(state) = self.windows.get(&id) else { return };
                self.window_secrets(id).until_closed(state.imports.1.clone()).use_secret(SecretUse::ImportSshIdentity(path), move |result| {
                    events.post(StoreEvent::SshKeyImported(id, request, result.ok().flatten()));
                });
            }
            Effect::UnlockConfig { request, passphrase } => self.unlock_config(id, request, passphrase),
            Effect::CancelConfigUnlock if self.config_startup == ConfigStartup::Prompt => {
                let access = self.config_access.clone();
                self.secrets.sync_config(move |_| {
                    if let Err(e) = with_access(&access, |guard| { guard.skip(); Ok(()) }) { tracing::error!("skip config: {e}"); }
                    None
                });
                self.finish_config_start(window, None);
            }
            Effect::CancelConfigUnlock => {}
            Effect::VaultAccessInput(password) => self.answer_vault_access(id, password),
            Effect::ProtectConfig { request, enabled, passphrase } => self.protect_config(id, request, enabled, passphrase),
            Effect::VaultCreate { passphrase } => self.vault_command(id, VaultCommand::Create(passphrase.into())),
            Effect::VaultUnlock { passphrase } => self.vault_command(id, VaultCommand::Unlock(passphrase.into())),
            Effect::VaultLock => self.vault_command(id, VaultCommand::Lock),
            Effect::VaultChange { old, new } => self.vault_command(id, VaultCommand::Change { old: old.into(), new: new.into() }),
            Effect::VaultErase { passphrase } => self.vault_command(id, VaultCommand::Erase(passphrase.map(Into::into))),
            Effect::VaultManage { action, passphrase, request } => {
                let events = self.store_events.clone();
                let Some(state) = self.windows.get(&id) else { return };
                self.secrets.manage(action, passphrase, state.imports.1.clone(), move |result| events.post(StoreEvent::VaultReply(id, request, result)));
            }
            Effect::SendFiles { pane, files } => {
                if let Some(s) = self.sessions.get(&(id, pane)) {
                    s.send_files(files);
                }
            }
            Effect::CancelTransfer { pane } => {
                if let Some(s) = self.sessions.get(&(id, pane)) {
                    s.cancel_transfer();
                }
            }
            Effect::AcceptTransfer { pane } => {
                if let Some(s) = self.sessions.get(&(id, pane)) {
                    s.accept_transfer();
                }
            }
            Effect::Files { pane, request } => {
                let failed = request.failure(aster_core::i18n::t("the connection is closed").into());
                if matches!(request, aster_core::files::FileRequest::View { preview: true, .. }) {
                    if let Some(state) = self.windows.get_mut(&id) {
                        if let Some(old) = state.preview.replace(pane).filter(|old| *old != pane) {
                            if let Some(remote) = self.remotes.get_mut(&(id, old)) { remote.cancel_preview(); }
                        }
                    }
                }
                let sent = self.remotes.get_mut(&(id, pane)).is_some_and(|r| r.submit(request, &self.downloads, &failed));
                if !sent {
                    if let Some(s) = self.windows.get_mut(&id) {
                        s.app.files_reply(pane, failed);
                    }
                }
            }
            Effect::Surface { backdrop, blur } => {
                let got = window.set_surface(backdrop, blur);
                if let Some(s) = self.windows.get_mut(&id) {
                    s.app.set_surface(got.translucent, got.backdrop);
                }
            }
            Effect::LoadBackgroundImage { revision, path } => {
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
            Effect::Beep => {
                if !P::beep() {
                    if let Some(s) = self.windows.get_mut(&id) {
                        s.app.flash_bell();
                        window.request_redraw();
                    }
                }
            }
            Effect::ImeArea(r) => window.set_ime_area(r),
            Effect::Extension(request) => self.extensions.send(id, request),
            Effect::Update(request) => {
                if let Some((cause, exe)) = self.updates.retry(id, &request) {
                    if let Some(state) = self.windows.get_mut(&id) { state.app.on_update(aster_core::update::UpdateEvent::Installing); }
                    self.prepare_restart_session(cause, exe);
                } else if !self.updates.submit(id, request) {
                    if let Some(state) = self.windows.get_mut(&id) {
                        state.app.on_update(aster_core::update::UpdateEvent::Failed(aster_core::update::error_off()));
                    }
                }
            }
        }
    }

    fn request_paste(&mut self, window: &Win<P>, target: PasteTarget) {
        let id = window.id();
        let Some(state) = self.windows.get_mut(&id) else { return };
        let Some(target) = state.app.bind_paste(Some(target)) else { return };
        let images = state.app.wants_clipboard_image(target);
        if images {
            let Some(destination) = state.app.image_paste_target() else { return };
            if state.pastes.first().is_some_and(|t| !state.app.wants_clipboard_image(t)) {
                state.pastes = Default::default();
            }
            if !state.pastes.begin(destination, target) {
                state.app.clipboard_failed(target, &std::io::ErrorKind::ResourceBusy.into());
                return;
            }
        }
        let events = self.store_events.clone();
        let worker = self.paste_images.clone();
        let result = window.terminal_clipboard(images, Box::new(move |data| {
            worker.submit(data, move |result| events.post(StoreEvent::TerminalClipboard(id, target, images, result)));
        }));
        if let Err(e) = result { self.store_events.post(StoreEvent::TerminalClipboard(id, target, images, Err(e))); }
    }

    fn update_ssh_password(&mut self, id: WindowId, request: u64, destination: String, options: Box<aster_core::profile::SshOptions>, value: Option<String>) {
        use aster_core::ssh::PasswordUpdate;
        let events = self.store_events.clone();
        let secrets = self.window_secrets(id);
        let value = value.map(crate::secrets::Sensitive::new);
        let success = if value.is_some() { PasswordUpdate::Saved } else { PasswordUpdate::Forgotten };
        self.secrets.resolve_key(move || {
            let home = P::home_dir().unwrap_or_default();
            crate::remote::password_key(&destination, &options, &home)
        }, move |key| {
            let update = match key {
                Ok(Some(key)) => {
                    secrets.use_secret(SecretUse::Write(key, value), move |result| {
                        events.post(StoreEvent::SshPassword(id, request, if result.is_ok() { success } else { PasswordUpdate::Failed }));
                    });
                    return;
                }
                Ok(None) => PasswordUpdate::MissingUser,
                Err(_) => PasswordUpdate::Failed,
            };
            events.post(StoreEvent::SshPassword(id, request, update));
        });
    }

    fn browse_ssh_keys(&mut self, id: WindowId, request: u64, directory: Option<PathBuf>, import: bool) {
        let events = self.store_events.clone();
        let started = std::thread::Builder::new().name("aster-ssh-keys".into()).spawn(move || {
            let files = crate::remote::key_files(directory, P::home_dir());
            events.post(StoreEvent::SshKeys(id, request, import, files.ok()));
        });
        if started.is_err() {
            self.store_events.post(StoreEvent::SshKeys(id, request, import, None));
        }
    }

    fn dock_spec(&self) -> Option<DockSpec> {
        let a = &self.config.appearance;
        let edge = match a.dock {
            Dock::Off => return None,
            Dock::Top => Edge::Top,
            Dock::Bottom => Edge::Bottom,
            Dock::Left => Edge::Left,
            Dock::Right => Edge::Right,
        };
        Some(DockSpec { edge, fill: a.dock_fill, space: a.dock_space, on_top: a.dock_always_on_top, screen: self.config.dock.selection() })
    }

    fn toggle_window(&mut self, window: &Win<P>) {
        let target = self.windows.get(&window.id()).and_then(|state| state.quake.target());
        let visible = window.is_visible();
        let show = !target.unwrap_or_else(|| visible && window.is_foreground());
        if show && visible && target.is_none() {
            if let Some(spec) = self.dock_spec() { window.dock(Some(spec)); }
        }
        self.quake_visibility(window, show);
    }

    fn quake_visibility(&mut self, window: &Win<P>, visible: bool) {
        let spec = if self.windows.keys().min() == Some(&window.id()) { self.dock_spec() } else { None };
        if let Some(state) = self.windows.get_mut(&window.id()) {
            state.quake.set_visible(window, visible, spec, state.app.animations(), state.app.clock());
            if visible && state.surface.shown() { window.request_redraw(); }
        }
    }

    fn apply_window_prefs(&mut self, window: &Win<P>) {
        if std::env::var_os("ASTER_CAPTURE").is_some() && std::env::var_os("ASTER_CAPTURE_PREFS").is_none() {
            return;
        }
        let spec = self.dock_spec();
        let (hotkey, dock) = self.applied.update(window.id(), &self.config.appearance.global_hotkey, spec);
        if hotkey {
            let name = self.config.appearance.global_hotkey.clone();
            let chord = Chord::parse(&name);
            if !name.trim().is_empty() && chord.is_none() {
                tracing::warn!("global hotkey {name:?} is not a valid key");
            }
            let (events, id) = (self.store_events.clone(), window.id());
            window.set_global_hotkey(chord.map(|c| (c.key, c.mods)), Box::new(move |bound| {
                if bound { return; }
                tracing::warn!("global hotkey {name} is unavailable");
                events.post(StoreEvent::HotkeyRefused(id, name));
            }));
        }
        if dock { window.dock(spec); }
    }

    fn session_state(&self, checkpoint: bool) -> SessionState {
        self.collect_session(checkpoint, Default::default())
    }

    fn collect_session(&self, checkpoint: bool, mut closing: crate::restart::Closing) -> SessionState {
        let mut ids: Vec<_> = self.windows.keys().copied().collect();
        ids.sort_unstable();
        let windows = ids.into_iter().map(|id| {
            let app = &self.windows[&id].app;
            if checkpoint { app.session_checkpoint() } else { closing.snapshot(id, app) }
        }).chain(self.pending.iter().chain(self.window_content.saved()).cloned())
            .chain((!checkpoint).then(|| self.retired.snapshot()).flatten());
        let windows = crate::session_store::saved_windows(windows, !checkpoint && self.config.terminal.remember_closed_tabs);
        SessionState { windows, recent: self.recent.clone(), recent_folders: self.recent_folders.clone() }
    }

    fn queue_session_save(&mut self, save: impl FnOnce() + Send + 'static) -> bool {
        self.checkpoint_schedule = Default::default();
        match &mut self.checkpoint {
            Some(store) => store.full(&self.local_spawns, save),
            None => self.local_spawns.enqueue_save(save),
        }
    }

    fn checkpoint_session(&mut self) {
        if !self.config.terminal.persistent_sessions || self.restarting || self.restart_preparing || self.closing_session
            || self.config_startup != ConfigStartup::Ready || capturing() || self.windows.is_empty() { return; }
        if self.checkpoint.is_none() {
            let Some(path) = self.session_destination.as_ref().and_then(|d| d.path()).map(std::path::Path::to_owned) else { return };
            let events = self.store_events.clone();
            match crate::session_store::Store::start(move |state| crate::session_store::persist(&path, state),
                move |revision, error| events.post(StoreEvent::Checkpoint(revision, error))) {
                Ok(store) => self.checkpoint = Some(store),
                Err(error) => {
                    tracing::warn!("checkpoint worker: {error}");
                    return;
                }
            }
        }
        let state = self.session_state(true);
        if !self.checkpoint.as_mut().unwrap().checkpoint(state) {
            tracing::warn!("checkpoint worker stopped");
            self.checkpoint = None;
        }
    }

    fn save_session(&mut self) -> bool {
        if capturing() || self.config_startup != ConfigStartup::Ready || self.windows.is_empty() { return true; }
        let Some(path) = self.session_destination.as_ref().and_then(|d| d.path()).map(std::path::Path::to_owned) else { return true };
        self.retry_save = false;
        let closing = if self.final_save.is_none() {
            crate::restart::Closing::take(self.windows.iter_mut().map(|(&id, s)| (id, &mut s.app)))
        } else { Default::default() };
        let (ready, wait) = crossbeam_channel::bounded::<crate::restart::FinalSave>(1);
        let (save, finished) = crate::local_spawn::tracked(move || {
            let Ok(save) = wait.recv() else { return };
            if let Err(e) = save.commit(|state| crate::session_store::save(&path, state)) { tracing::warn!("{}: {e}", path.display()); }
        });
        self.session_save = Some(finished);
        if !self.queue_session_save(save) {
            closing.return_to(self.windows.iter_mut().map(|(&id, s)| (id, &mut s.app)));
            self.checkpoint = None;
            self.retry_save = true;
            tracing::error!("final session save refused");
            return false;
        }
        let save = crate::restart::FinalSave::capture(self.final_save.as_ref(), || self.collect_session(false, closing));
        self.final_save = Some(save.clone());
        ready.try_send(save).is_ok()
    }

    fn stop_session(&mut self, window: WindowId, pane: PaneId, host_id: Option<u64>, detach: bool) {
        self.scans.cancel((window, pane));
        self.tasks.close(pane);
        self.notifications.forget(pane);
        if let Some(session) = self.sessions.remove(&(window, pane)) {
            let mut session = session;
            session.access_lease.take();
            self.relocate_access(window, pane, None);
            self.local_spawns.stop(session, detach);
        } else if let Some(host_id) = host_id.filter(|_| !detach) {
            self.local_spawns.kill_detached::<P>(host_id);
        }
    }

    fn start_serial(&mut self, window: WindowId, pane: PaneId, terminal: aster_core::app::Shared) {
        let start = self.session_start(window, pane);
        let wake = start.flow.completion();
        let screen = terminal.clone();
        let connected = clear_on_connect(&terminal, self.windows.get(&window).is_some_and(|state| state.app.pane_clears_after_connect(pane)), self.waker.clone());
        let serial = self.serials.get_mut(&(window, pane)).expect("serial session");
        let events = self.store_events.clone();
        let notice = crate::session::ConnectionNotice::default();
        let pending = notice.clone();
        let connected = move || { connected(); pending.connected(); events.post(StoreEvent::StreamConnected(window, pane)); };
        let events = self.store_events.clone();
        let confirmed = move |baud| events.post(StoreEvent::SerialSpeed(window, pane, baud));
        let spawned = match serial.connect(connected, confirmed, move |message| {
            let clean: String = message.chars().filter(|c| !c.is_control()).collect();
            screen.lock().feed(format!("\r\n\x1b[2m[{clean}]\x1b[0m\r\n").as_bytes());
            wake();
        }) {
            Ok(spawned) => spawned,
            Err(error) => {
                self.serials.remove(&(window, pane));
                if let Some(state) = self.windows.get_mut(&window) { state.app.spawn_failed(pane, &error.to_string()); }
                return;
            }
        };
        if let Some(mut session) = self.try_session(start, spawned, terminal, false) {
            session.connection = Some(notice);
            self.sessions.insert((window, pane), session);
        }
    }

    fn pane_owner(&self, original: WindowId, pane: PaneId) -> WindowId {
        if self.windows.get(&original).is_some_and(|s| s.app.terminal(pane).is_some()) { return original; }
        self.windows.iter().find(|(_, s)| s.app.terminal(pane).is_some()).map_or(original, |(&id, _)| id)
    }

    fn move_window_pane(&mut self, from: WindowId, to: WindowId, pane: PaneId) -> bool {
        if from == to { return false; }
        let [Some(source), Some(target)] = self.windows.get_disjoint_mut([&from, &to]) else { return false };
        if !source.app.move_live_pane(pane, &mut target.app) { return false; }
        self.command_routes.moved(from, to);
        source.views.moved(&mut target.views, pane);
        let old = (from, pane);
        self.scans.cancel(old);
        let new = (to, pane);
        if let Some(raw) = source.output.remove(&pane) { target.output.insert(pane, raw); }
        if let Some(session) = self.sessions.remove(&old) {
            if let Some(owner) = &session.file_owner { owner.store(to, std::sync::atomic::Ordering::Release); }
            session.move_output(target.flow.clone());
            self.sessions.insert(new, session);
        }
        if let Some(mut input) = self.remotes.remove(&old) {
            input.cancel_preview();
            self.remotes.insert(new, input);
        }
        if let Some(serial) = self.serials.remove(&old) { self.serials.insert(new, serial); }
        self.local_spawns.move_pending(old, new);
        target.activate_after_move = true;
        self.relocate_access(from, pane, Some(to));
        self.waker.wake();
        true
    }

    fn try_session(&mut self, start: crate::session::Start, spawned: aster_platform::Spawned, terminal: aster_core::app::Shared, reattached: bool) -> Option<Session> {
        let (window, pane) = (start.window, start.pane);
        if let Some(state) = self.windows.get_mut(&window) {
            let waker = self.waker.clone();
            crate::stream::watch_login(&mut state.app, pane, &*spawned.pty, move || waker.wake());
        }
        match Session::try_start(start, spawned, terminal.clone()) {
            Ok(session) => Some(session),
            Err((error, spawned)) => {
                self.local_spawns.rollback(*spawned, reattached);
                self.extensions.watch(pane, None);
                self.remotes.remove(&(window, pane));
                self.serials.remove(&(window, pane));
                terminal.lock().set_image_shell_pid(0);
                if let Some(state) = self.windows.get_mut(&window) {
                    if !reattached { state.app.set_pane_host_id(pane, None); }
                    state.app.spawn_failed(pane, &error.to_string());
                }
                None
            }
        }
    }

    fn session_start(&mut self, window: WindowId, pane: PaneId) -> crate::session::Start {
        let state = self.windows.get_mut(&window).expect("session window");
        let raw_output = state.output.entry(pane).or_default().clone();
        self.extensions.watch(pane, state.app.pane_allows_output_stream(pane).then(|| raw_output.reader()));
        let events = self.store_events.clone();
        let log = crate::session_log::Log::for_pane(pane, crate::config_dir::<P>().map(ToOwned::to_owned), Arc::new(move |serial, active, error| {
            events.post(StoreEvent::SessionLog(window, pane, serial, active, error));
        }));
        crate::session::Start { log, log_job: state.app.take_initial_log_job(pane), flow: state.flow.clone(), raw_output,
            window, pane, downloads: self.downloads.clone(), exits: self.exit_tx.clone(), notes: self.note_tx.clone() }
    }

    fn window_secrets(&self, window: WindowId) -> WindowSecrets {
        let events = self.store_events.clone();
        WindowSecrets::new(self.secrets.clone(), move |issue, reply| {
            events.post(StoreEvent::VaultAccess(window, AccessPrompt { issue, reply, session: None }));
        })
    }

    fn queue_access(&mut self, window: WindowId, prompt: AccessPrompt) {
        if let Some(state) = self.windows.get_mut(&window) {
            let queue = self.vault_access.entry(window).or_default();
            if queue.is_empty() { state.app.prompt_vault_access(prompt.issue); }
            queue.push_back(prompt);
        }
    }

    fn relocate_access(&mut self, window: WindowId, pane: PaneId, target: Option<WindowId>) {
        let Some(queue) = self.vault_access.get_mut(&window) else { return };
        let belongs = |item: &AccessPrompt| item.session.as_ref().is_some_and(|(id, _)| *id == pane);
        let active = queue.front().is_some_and(belongs);
        let (moved, kept) = std::mem::take(queue).into_iter().partition::<VecDeque<_>, _>(belongs);
        *queue = kept;
        if active {
            if let Some(state) = self.windows.get_mut(&window) {
                if let Some(prompt) = queue.front() {
                    state.app.prompt_vault_access(prompt.issue);
                } else {
                    state.app.dismiss_config_unlock();
                }
            }
        }
        if queue.is_empty() { self.vault_access.remove(&window); }
        if let Some(to) = target {
            for prompt in moved { self.queue_access(to, prompt); }
        }
    }

    fn answer_vault_access(&mut self, window: WindowId, password: Option<String>) {
        let Some(queue) = self.vault_access.get_mut(&window) else { return };
        if let Some(prompt) = queue.pop_front() {
            (prompt.reply)(password);
        }
        if let Some(prompt) = queue.front() {
            if let Some(state) = self.windows.get_mut(&window) {
                state.app.prompt_vault_access(prompt.issue);
            }
        } else {
            self.vault_access.remove(&window);
        }
    }

    fn vault_command(&self, window: WindowId, command: VaultCommand) {
        let Some(state) = self.windows.get(&window) else { return };
        let request = state.app.vault_request_id();
        let events = self.store_events.clone();
        let locking = matches!(command, VaultCommand::Lock);
        self.secrets.command(command, move |result| {
            if let (true, Err(issue)) = (locking, &result) { events.post(StoreEvent::SecretFailed(window, *issue)); }
            events.post(StoreEvent::VaultReply(window, request, result));
        });
    }

    fn show_vault(&mut self, view: VaultView) {
        for s in self.windows.values_mut() {
            s.app.vault_state(view.clone());
        }
        self.vault_view = view;
    }

    fn show_sync(&mut self) {
        for state in self.windows.values_mut() {
            state.app.set_sync_view(self.sync_view.clone());
        }
    }

    fn request_config_sync(&mut self, operation: aster_core::sync::Operation) {
        use aster_core::sync::{Issue, Operation, Status};
        if operation == Operation::Automatic && !self.sync_view.allows_automatic() { return; }
        if !self.config.sync.ready() || self.sync_requested.is_some() || self.config_startup != ConfigStartup::Ready
            || self.raw_save_pending || self.restarting || self.config.read_only() && operation != Operation::List { return; }
        let preferences = self.config.sync.clone();
        let cancelled = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.sync_requested = Some((preferences.clone(), cancelled.clone()));
        self.sync_view.begin(&operation);
        let worker = self.sync.clone();
        let events = self.store_events.clone();
        if !self.secrets.sync_config(move |_| {
            if !worker.request(preferences, operation, cancelled) {
                events.post(StoreEvent::Sync(crate::sync::Event::Finished(Err(Issue::Unavailable))));
            }
            None
        }) {
            self.sync_requested = None;
            self.sync_view.finish(Status::Error(Issue::Unavailable));
        }
        self.show_sync();
    }

    fn automatic_config_sync(&mut self) {
        if self.config.sync.automatic {
            self.request_config_sync(aster_core::sync::Operation::Automatic);
        }
    }

    fn sync_event(&mut self, event: crate::sync::Event) {
        use aster_core::sync::Status;
        match event {
            crate::sync::Event::Machine(machine) => {
                self.sync_view.machine = machine;
                self.automatic_config_sync();
            }
            crate::sync::Event::Tick => return self.automatic_config_sync(),
            crate::sync::Event::Finished(result) => {
                let current = self.sync_requested.take().is_some_and(|(preferences, cancelled)| !cancelled.load(std::sync::atomic::Ordering::Acquire) && preferences.same_target(&self.config.sync));
                if !current {
                    self.sync_view.finish(Status::Idle);
                    self.show_sync();
                    self.request_config_sync(aster_core::sync::Operation::List);
                    return;
                }
                match result {
                    Ok(report) => {
                        self.sync_view.entries = report.entries;
                        self.sync_view.synced = report.synced;
                        self.sync_view.finish(report.saved.map_or(Status::Idle, Status::Synced));
                        if let Some(name) = report.conflict {
                            if let Some(state) = self.request_target().and_then(|id| self.windows.get_mut(&id)) {
                                state.app.notify_sync_conflict(&name);
                            }
                            self.sync_view.conflict = Some(name);
                        } else if !report.git_conflicts.is_empty() {
                            if let Some(state) = self.request_target().and_then(|id| self.windows.get_mut(&id)) {
                                state.app.notify_git_sync_conflicts(&report.git_conflicts);
                            }
                            self.sync_view.conflict = None;
                            self.sync_view.git_conflicts = report.git_conflicts;
                        }
                        if report.applied { self.reload_config(true); }
                    }
                    Err(issue) => {
                        self.sync_view.finish(Status::Error(issue));
                        self.reload_config(true);
                    }
                }
            }
        }
        self.show_sync();
    }

    fn start_suggestion(&mut self) {
        let Some((job, stopped)) = self.tasks.suggestions.next() else { return };
        let crate::latest::Job { window, pane, request: seq, data: (generation, word) } = job;
        self.store_events.request("aster-executable", word, move |word| {
            let name = crate::executable_names::find(&word).filter(|_| !stopped.load(std::sync::atomic::Ordering::Acquire));
            StoreEvent::Executable(window, pane, generation, seq, name)
        }, |_, _| StoreEvent::Executable(window, pane, generation, seq, None));
    }

    fn start_status_checks(&mut self) {
        while let Some((job, stopped)) = self.tasks.status.next() {
            let crate::latest::Job { window, pane, request, data: dir } = job;
            self.store_events.request("aster-git", dir,
                move |dir| StoreEvent::GitStatus(window, pane, request, crate::git_info::read::<P>(&dir, stopped)),
                |_, _| StoreEvent::GitStatus(window, pane, request, None));
        }
    }

    fn drain_store(&mut self) {
        if self.restarting { return; }
        let mut completed = None;
        for _ in 0..128 {
            let Ok(mut event) = self.store_rx.try_recv() else { break };
            event.follow_pane(|id, pane| self.pane_owner(id, pane));
            match event {
                StoreEvent::PaneSearch(id, job, update) => {
                    if let Some(state) = self.windows.get_mut(&id) { state.app.pane_search_update(job, update); }
                }
                StoreEvent::SessionSearch(id, reply) => {
                    if let Some(state) = self.windows.get_mut(&id) {
                        state.app.session_search_reply(reply);
                    }
                }
                StoreEvent::WorkspaceRoot(id, pane, dir, root) => {
                    if let Some(state) = self.windows.get_mut(&id) {
                        state.app.workspace_folder_found(pane, &dir);
                        if let Some(root) = root { state.app.workspace_root_resolved(pane, &dir, &root); }
                    }
                }
                StoreEvent::EnvSet(id, pane, generation, prepared) => {
                    let Some(state) = self.windows.get_mut(&id) else { continue };
                    if !state.app.env_target(pane, generation) { state.app.env_set_failed(); continue; }
                    let events = self.store_events.clone();
                    if !self.sessions.get(&(id, pane)).zip(prepared).is_some_and(|(session, env)| session.apply_environment(env, move || events.post(StoreEvent::EnvSet(id, pane, generation, None)))) {
                        state.app.env_set_failed();
                    }
                }
                StoreEvent::LayoutWorktree(id, work, result) => {
                    if let Some(state) = self.windows.get_mut(&id) { state.app.layout_worktree_ready(*work, result); }
                }
                StoreEvent::Executable(id, pane, generation, seq, name) => {
                    self.tasks.suggestions.finish(pane, seq);
                    self.start_suggestion();
                    if let Some(state) = self.windows.get_mut(&id) { state.app.executable_found(pane, generation, seq, name); }
                }
                StoreEvent::GitStatus(id, pane, request, info) => {
                    self.tasks.status.finish(pane, request);
                    self.start_status_checks();
                    if let Some(state) = self.windows.get_mut(&id) {
                        state.app.set_git_status(pane, request, info);
                    }
                }
                StoreEvent::TerminalImport(id, request, reply) => {
                    if let Some(state) = self.windows.get_mut(&id) { state.app.terminal_import_ready(request, reply); }
                }
                StoreEvent::SchemeFiles(id, files) => {
                    if let Some(state) = self.windows.get_mut(&id) {
                        state.app.import_scheme_files(files);
                    }
                }
                StoreEvent::DebugViewer(id, result) => {
                    if let Some(state) = self.windows.get_mut(&id) { state.app.debug_view_ready(result); }
                }
                StoreEvent::OutputPathError(id) => {
                    if let Some(state) = self.windows.get_mut(&id) {
                        state.app.output_path_failed();
                    }
                }
                StoreEvent::EditRefused(id) => {
                    if let Some(state) = self.windows.get_mut(&id) { state.app.edit_refused(); }
                }
                StoreEvent::Exported(id, name, result) => match result {
                    Ok(path) => self.store_events.open::<P>(id, &path.to_string_lossy()),
                    Err(error) => {
                        tracing::error!("{name}: {error}");
                        if let Some(state) = self.windows.get_mut(&id) { state.app.export_failed(&name, &error); }
                    }
                },
                StoreEvent::Extensions(crate::extensions::Event::Snapshot(snapshot)) => {
                    crate::crash::active_extensions(&snapshot);
                    for state in self.windows.values_mut() {
                        state.app.set_extensions(snapshot.clone());
                    }
                    self.installed_extensions = snapshot;
                }
                StoreEvent::Extensions(crate::extensions::Event::Actions { extension, source }) => {
                    self.extension_actions.push(extension, source);
                }
                StoreEvent::Extensions(crate::extensions::Event::CommandFailed(window, error)) => {
                    if let Some(state) = self.windows.get_mut(&window) {
                        state.app.extension_action(aster_core::extensions::Action::Notify(error.message()));
                    }
                }
                StoreEvent::Extensions(crate::extensions::Event::Reply(window, reply)) => {
                    if let Some(state) = self.windows.get_mut(&window) {
                        state.app.extension_reply(reply);
                    }
                }
                StoreEvent::Sync(event) => self.sync_event(event),
                StoreEvent::Launcher(window, result) => match result {
                    Ok(installed) => {
                        self.launcher_installed = Some(installed);
                        for state in self.windows.values_mut() {
                            state.app.set_launcher_installed(installed);
                        }
                    }
                    Err(e) => {
                        tracing::warn!("applications menu: {e}");
                        if let Some(state) = window.and_then(|id| self.windows.get_mut(&id)) {
                            state.app.launcher_error(&e.to_string());
                        }
                    }
                },
                StoreEvent::ConfigEncryption(encrypted) => {
                    if encrypted != self.config.vault.encrypt_config {
                        let mut config = self.config.clone();
                        config.vault.encrypt_config = encrypted;
                        self.apply_config(config);
                        self.reload_config(true);
                    }
                    for state in self.windows.values_mut() {
                        state.app.set_config_encrypted(encrypted);
                    }
                }
                StoreEvent::ConfigOpened(window, request, result) => {
                    if let Some(state) = self.windows.get_mut(&window).filter(|state| state.app.config_unlock_waiting(request)) {
                        match result {
                            Ok(config) => self.startup_config = Some((window, config)),
                            Err(issue) => state.app.config_unlock_error(request, issue),
                        }
                    }
                }
                StoreEvent::BackgroundImage { window, revision, bitmap } => {
                    if let Some(state) = self.windows.get_mut(&window) {
                        state.app.background_image_loaded(revision, bitmap);
                    }
                }
                StoreEvent::ForegroundChildren(id, answers) => {
                    if let Some(s) = self.windows.get_mut(&id) {
                        crate::foreground_probe::deliver(Ok(answers), |batch| s.app.foreground_children_ready(batch));
                    }
                }
                StoreEvent::CommandProbe { request, busy } => {
                    self.command_routes.finish(request, &mut self.windows, |state| state.app.command_probe_finished(request, busy));
                }
                StoreEvent::VaultAccess(window, prompt) => {
                    if prompt.session.as_ref().is_some_and(|(_, cancel)| cancel.try_recv().is_err_and(|e| e.is_disconnected())) { continue; }
                    self.queue_access(window, prompt);
                }
                StoreEvent::SecretFailed(window, issue) => {
                    if let Some(state) = self.windows.get_mut(&window) { state.app.secret_request_failed(issue); }
                }
                StoreEvent::VaultReply(window, request, result) => {
                    if let Some(state) = self.windows.get_mut(&window) {
                        state.app.vault_reply(request, result);
                    }
                }
                StoreEvent::Vault(update) => {
                    if let Some(sealed) = update.sealed.filter(|sealed| sealed != &self.config.vault.sealed) {
                        let mut config = self.config.clone();
                        config.vault.sealed = sealed;
                        self.apply_config(config);
                        self.reload_config(true);
                    }
                    self.show_vault(update.view);
                }
                StoreEvent::FontFaces(window, family, result) => {
                    if let Some(state) = self.windows.get_mut(&window) {
                        match result {
                            Ok(faces) => state.app.set_font_faces(family, faces),
                            Err(error) => state.app.font_faces_failed(&family, &error),
                        }
                    }
                }
                StoreEvent::FontFamilies { monospace, all } => {
                    for state in self.windows.values_mut() {
                        state.app.set_font_families(monospace.clone(), all.clone());
                    }
                    self.font_families = Some((monospace, all));
                }
                StoreEvent::FileSearch(id, update) => { if let Some(state) = self.windows.get_mut(&id) { state.app.file_search_update(update); } }
                StoreEvent::StreamConnected(id, pane) => {
                    if let Some(session) = self.sessions.get(&(id, pane)) {
                        if session.connection.as_ref().is_some_and(crate::session::ConnectionNotice::take) {
                            if let Some(state) = self.windows.get_mut(&id) { state.app.group_result(pane, true); }
                        }
                    }
                }
                StoreEvent::SerialSpeed(id, pane, baud) => {
                    if let Some(state) = self.windows.get_mut(&id) { state.app.serial_speed_confirmed(pane, baud); }
                }
                StoreEvent::ProfileFiles(rows) => {
                    self.sources.files = rows;
                    self.refresh_profiles();
                }
                StoreEvent::SshProfiles(revision, rows) => {
                    if self.sources.accept(revision, rows) { self.refresh_profiles(); }
                }
                StoreEvent::Containers(rows) => {
                    self.scanning_containers = false;
                    self.sources.containers = rows;
                    self.refresh_profiles();
                }
                StoreEvent::SerialPorts(id, pane, scan, result) => {
                    if !self.scans.accept((id, pane), scan) { continue; }
                    if let Some(s) = self.windows.get_mut(&id) {
                        let ports = result.unwrap_or_else(|e| {
                            tracing::warn!("serial port scan: {e}");
                            s.app.extension_action(aster_core::extensions::Action::Notify(e.to_string()));
                            Vec::new()
                        });
                        s.app.serial_ports_ready(pane, ports);
                    }
                }
                StoreEvent::LocalSessionInfo(id, pane, result) => {
                    if let Some(s) = self.windows.get_mut(&id) { s.app.local_session_info(pane, result); }
                }
                StoreEvent::HotkeyRefused(id, key) => {
                    if let Some(state) = self.windows.get_mut(&id) { state.app.global_hotkey_refused(&key); }
                }
                StoreEvent::ClipboardFailed(id) => {
                    if let Some(state) = self.windows.get_mut(&id) {
                        let text = aster_core::i18n::tf("Failed: {error}", &[("error", aster_core::i18n::t("Copy"))]);
                        state.app.extension_action(aster_core::extensions::Action::Notify(text));
                    }
                }
                StoreEvent::TerminalClipboard(id, target, ordered, result) => {
                    if let Some(s) = self.windows.get_mut(&id) {
                        let deliver = |target, result| crate::paste_image::deliver(&mut s.app, target, result);
                        if ordered { s.pastes.complete(target, result, deliver); }
                        else { crate::paste_image::deliver(&mut s.app, target, result); }
                    }
                }
                StoreEvent::SessionLog(id, pane, serial, active, error) => {
                    if let Some(s) = self.windows.get_mut(&id).filter(|s| s.app.terminal(pane).is_some()) {
                        s.app.session_log_status(pane, serial, active, None);
                        if let Some(error) = error {
                            let text = aster_core::i18n::tf("Session log failed: {error}", &[("error", &error)]);
                            s.app.extension_action(aster_core::extensions::Action::Notify(text));
                        }
                    }
                }
                StoreEvent::CrashClipboard(id, result) => { if let Some(s) = self.windows.get_mut(&id) { s.app.crash_clipboard(result); } }
                StoreEvent::ManagedSessions(id, request, result) => {
                    if let Some(state) = self.windows.get_mut(&id) { state.app.managed_sessions(request, result); }
                }
                StoreEvent::ConfigChanged => self.reload_config(true),
                StoreEvent::Config(revision, stamp, source, config) => {
                    if self.writes.read_revision == revision && !self.raw_save_pending {
                        self.config_stamp = stamp;
                        let repaired = self.writes.read(config.as_ref().err().cloned().unwrap_or(ConfigStatus::Valid));
                        self.show_config_status(self.writes.status());
                        if let Ok(config) = config {
                            if !self.writes.pending() && *config != self.config {
                                self.apply_config(*config);
                            }
                        }
                        for state in self.windows.values_mut() {
                            state.app.set_config_editor_source(source.clone());
                        }
                        if repaired { self.save_config(self.config.to_text(), None); }
                    }
                }
                StoreEvent::StartMenuShortcut(window, result) => match result {
                    Ok(exists) => {
                        self.start_menu_shortcut = exists;
                        for state in self.windows.values_mut() {
                            state.app.set_start_menu_shortcut(exists);
                        }
                    }
                    Err(error) => {
                        tracing::warn!("Start menu shortcut: {error}");
                        if let Some(state) = window.and_then(|id| self.windows.get_mut(&id)) {
                            state.app.start_menu_shortcut_error(&error.localized());
                        }
                    }
                },
                StoreEvent::InstallationError(id, error) => {
                    if let Some(state) = self.windows.get_mut(&id) {
                        state.app.installation_error(&error.to_string());
                    }
                }
                StoreEvent::DefaultTerminal(window, result) => match result {
                    Ok(status) => {
                        self.default_terminal = status;
                        for state in self.windows.values_mut() {
                            state.app.set_default_terminal_state(status);
                        }
                    }
                    Err(error) => {
                        tracing::warn!("default terminal: {error}");
                        if let Some(state) = window.and_then(|id| self.windows.get_mut(&id)) {
                            state.app.default_terminal_error(&error.localized());
                        }
                    }
                },
                StoreEvent::SyncToken(window, url, result) => {
                    if self.config.sync.url == url {
                        if let Some(state) = self.windows.get_mut(&window) { state.app.sync_token_saved(result); }
                    }
                }
                StoreEvent::ArchiveLine(window, pane, request, line, result) => {
                    if let Some(state) = self.windows.get_mut(&window) { state.app.archive_line(pane, request, line, result); }
                }
                StoreEvent::GitDiff(id, pane, version, result) => {
                    if let Some(state) = self.windows.get_mut(&id) { state.app.git_view_ready(pane, version, result); }
                }
                StoreEvent::FileViewer(id, source, result, line, target, origin) => {
                    if let Some(state) = self.windows.get_mut(&id) { state.app.file_view_from(source, result, line, target, origin); }
                }
                StoreEvent::ProjectCommands(id, request, result) => {
                    if let Some(state) = self.windows.get_mut(&id) { state.app.project_commands_loaded(request, result); }
                }
                StoreEvent::History(reply) => match reply {
                    crate::command_history::Reply::Loaded(id, answer) => {
                        if let (Some(state), Some((request, result))) = (self.windows.get_mut(&id), answer.take()) {
                            state.app.history_loaded(request, result);
                        }
                    }
                    crate::command_history::Reply::Error(id, error) => {
                        if let Some(state) = self.windows.get_mut(&id) { state.app.command_history_error(&error); }
                    }
                },
                StoreEvent::ConfigStatus(revision, error, retry) => {
                    if self.writes.commit(revision, error) {
                        if retry { self.writes.schedule_retry(std::time::Instant::now()); }
                        if !self.raw_save_pending { self.reload_config(true); }
                        self.show_config_status(self.writes.status());
                    }
                }
                StoreEvent::RawConfigSaved(id, result) => {
                    self.raw_save_pending = false;
                    let refused = self.writes.finish_raw(result.is_ok());
                    match result {
                        Ok((text, config)) => {
                            let kept = refused.and_then(|base| crate::config_file::keep_refused_edits(&base, &self.config, &config).ok());
                            self.config_stamp = None;
                            self.apply_config(*config);
                            self.show_config_status(self.writes.status());
                            for (&window, state) in &mut self.windows {
                                if id == window {
                                    state.app.config_editor_saved(text.clone());
                                } else {
                                    state.app.set_config_editor_source(Ok(Some(text.clone())));
                                }
                            }
                            if let Some(kept) = kept.filter(|kept| *kept != self.config) { self.save_config(kept.to_text(), None); }
                        }
                        Err(error) => {
                            if let Some(state) = self.windows.get_mut(&id) {
                                state.app.config_editor_failed(error);
                            }
                            self.reload_config(true);
                        }
                    }
                }
                StoreEvent::RestartReady(revision, _, _) if !self.restart_revision.current(revision) => continue,
                StoreEvent::RestartReady(_, id, result) => match result {
                    Ok(exe) => self.prepare_restart_session(Restart::Settings(id), exe),
                    Err(error) => self.restart_error(Restart::Settings(id), &error),
                },
                StoreEvent::Checkpoint(revision, error) => {
                    if let Some(error) = self.checkpoint.as_mut().and_then(|store| store.confirm(revision, error)) {
                        tracing::warn!("session checkpoint: {error}");
                        let text = aster_core::i18n::tf("Cannot write {file}", &[("file", "session.json")]);
                        if let Some(window) = self.request_target().and_then(|id| self.windows.get_mut(&id)) {
                            window.app.extension_action(aster_core::extensions::Action::Notify(text));
                        }
                    }
                }
                StoreEvent::RestartSessionSaved(revision, cause, result) => {
                    if self.restart_revision.current(revision) { completed = Some((revision, cause, result)); }
                }
                StoreEvent::DefaultConfig(window, result) => match result {
                    Ok(path) => self.store_events.open::<P>(window, &path.to_string_lossy()),
                    Err(e) => {
                        tracing::error!("defaults.toml: {e}");
                        if let Some(s) = self.windows.get_mut(&window) {
                            s.app.settings_file_error(&aster_core::i18n::io_error(&e));
                        }
                    }
                },
                StoreEvent::SshPassword(window, request, result) => {
                    if let Some(state) = self.windows.get_mut(&window) { state.app.ssh_password_updated(request, result); }
                }
                StoreEvent::SshKeys(window, request, import, result) => {
                    if let Some(state) = self.windows.get_mut(&window) { state.app.ssh_key_files(request, import, result); }
                }
                StoreEvent::SshKeyImported(window, request, result) => {
                    if let Some(state) = self.windows.get_mut(&window) { state.app.ssh_identity_imported(request, result); }
                }
                StoreEvent::Known { window, pane, key, line, known } => {
                    if let Some(s) = self.windows.get_mut(&window) {
                        if s.app.password_prompt(pane).is_some_and(|p| p.key == key && p.line == line) {
                            s.app.secret_known(pane, known);
                        }
                    }
                }
                StoreEvent::TypeSecret { window, pane, session, request, enter, result } => {
                    let Some(state) = self.windows.get_mut(&window) else { continue };
                    if !state.app.accept_type_secret(pane, request) { continue; }
                    match result {
                        Ok(Some(value)) => {
                            if !self.sessions.get(&(window, pane)).filter(|s| s.id() == session).is_some_and(|s| s.type_secret(value, enter)) {
                                state.app.secret_input_error(None);
                            }
                        }
                        Ok(None) => state.app.secret_input_error(Some(VaultIssue::EntryMissing)),
                        Err(issue) => state.app.secret_input_error(Some(issue)),
                    }
                }
                StoreEvent::Fill { window, pane, session, key, request, result } => {
                    let Some(state) = self.windows.get_mut(&window) else { continue };
                    let Some(secret) = state.app.finish_secret_fill(pane, &key, request, result) else { continue };
                    let submitted = session.zip(self.sessions.get(&(window, pane))).is_some_and(|(expected, s)| s.fill_secret(expected, secret));
                    if !submitted { state.app.secret_input_error(None); }
                }
            }
        }
        if !self.store_rx.is_empty() { self.waker.wake(); }
        if let Some((revision, cause, result)) = completed {
            if self.restart_revision.current(revision) && !self.admit_restart(cause) { return; }
            self.drain_local_spawns();
            let history = self.config.terminal.remember_closed_tabs;
            if let Some(current) = self.restart_revision.confirm(revision, || Self::restart_layout(&self.windows, history)) {
                match result {
                    Ok(exe) if !current || self.resuming_shells() => self.prepare_restart_session(cause, exe),
                    Ok(exe) => {
                        crate::update::schedule_relaunch(exe);
                        self.finish_restart();
                        return;
                    }
                    Err(error) => self.restart_error(cause, &error),
                }
            }
        }
        if self.extension_actions.is_empty() { return; }
        let target = self.request_target().and_then(|id| self.windows.get_mut(&id));
        let mut target = target.map(|state| &mut state.app);
        let more = self.extension_actions.drain(|extension, action| {
            if !self.config.extensions.disabled.iter().any(|id| id == extension) {
                if let Some(app) = &mut target { app.extension_action(action); }
            }
        });
        if more { self.waker.wake(); }
    }

    fn drain_updates(&mut self) {
        while let Some((job, reply)) = self.updates.receive() {
            let owner = job.owner;
            let target = self.windows.contains_key(&owner).then_some(owner).or_else(|| self.request_target());
            match reply {
                crate::update::Reply::Ui(event) => {
                    let Some(id) = target else { continue };
                    let Some(state) = self.windows.get_mut(&id) else { continue };
                    if let Some(notice) = crate::update::deliver(owner, id, &mut state.app, event) {
                        state.queued.push_back((vec![Effect::Notify(notice)], None));
                    }
                }
                crate::update::Reply::Restart(exe, _) => {
                    self.prepare_restart_session(Restart::Installed(job), exe);
                }
            }
        }
    }

    fn restart_error(&mut self, cause: Restart, error: &str) {
        self.restart_revision.cancel();
        self.restart_wait = None;
        self.restart_preparing = false;
        self.launches.resume();
        self.waker.wake();
        let owner = cause.owner();
        let Some(id) = self.windows.contains_key(&owner).then_some(owner).or_else(|| self.request_target()) else { return };
        if let Some(state) = self.windows.get_mut(&id) {
            self.updates.restart_failed(cause, id, &mut state.app, error);
        }
    }

    fn resuming_shells(&self) -> bool {
        self.local_spawns.resuming() || self.windows.values().any(|state| state.app.has_managed_resume())
    }

    fn prepare_restart_session(&mut self, cause: Restart, exe: PathBuf) {
        if !self.admit_restart(cause) { return; }
        self.restart_preparing = true;
        self.drain_local_spawns();
        self.restart_wait = None;
        if self.resuming_shells() {
            self.restart_revision.cancel();
            self.restart_wait = Some((cause, exe, std::time::Instant::now() + std::time::Duration::from_secs(8)));
            return;
        }
        if capturing() {
            crate::update::schedule_relaunch(exe);
            self.finish_restart();
            return;
        }
        let Some(destination) = &self.session_destination else {
            return self.restart_error(cause, aster_core::i18n::t("Config folder unavailable"));
        };
        let Some(path) = destination.restart_path().map(std::path::Path::to_owned) else {
            return self.restart_error(cause, &destination.warning().unwrap_or_default());
        };
        let save = crate::restart::FinalSave::for_restart(self.final_save.as_ref(), !self.windows.is_empty(),
            !self.pending.is_empty() || self.window_content.saved().next().is_some(), || self.session_state(false));
        let revision = self.restart_revision.begin(Self::restart_layout(&self.windows, self.config.terminal.remember_closed_tabs));
        let events = self.store_events.clone();
        if !self.queue_session_save(move || {
            let result = save.map_or(Ok(()), |save| save.commit(|state| crate::session_store::save(&path, state)));
            events.post(StoreEvent::RestartSessionSaved(revision, cause, crate::session_store::restart(result, exe)));
        }) {
            self.restart_error(cause, aster_core::settings::restart_unsaved());
        }
    }

    fn restart_layout(windows: &HashMap<WindowId, State<P>>, history: bool) -> crate::restart::Layout {
        let mut layout: Vec<_> = windows.iter().map(|(&id, state)| (id, state.app.restart_panes(), crate::restart::checkpoint(&state.app, history))).collect();
        layout.sort_unstable_by_key(|entry| entry.0);
        crate::restart::Layout(layout, history)
    }

    fn finish_restart(&mut self) {
        self.restart_revision.cancel();
        self.stop_forwarding();
        self.restart_preparing = false;
        self.closing_session = true;
        self.restarting = true;
        self.waker.wake();
    }

    fn remember_placement(&self, window: &Win<P>) {
        if self.config.window.remember_geometry && self.config_startup == ConfigStartup::Ready && !capturing() {
            *self.pending_placement.lock().unwrap() = Some(window.placement());
        }
    }

    fn close_window(&self, window: &Win<P>) {
        close_with_placement(self.geometry_window == Some(window.id()), window.is_fullscreen(), self.dock_spec().is_some(),
            || self.remember_placement(window), || window.close());
    }

    fn drain_local_spawns(&mut self) {
        while let Some(mut ready) = self.local_spawns.next() {
            let (id, pane) = ready.key;
            let id = self.pane_owner(id, pane);
            let Some(mut pending) = ready.claim(&mut self.local_spawns, id) else { continue };
            let Some(state) = self.windows.get_mut(&id) else { continue };
            if state.app.terminal(pane).is_none() {
                continue;
            }
            let reattached = ready.replay.is_some();
            state.app.finish_pane_restore(pane, reattached);
            if let Some(text) = ready.notice.take() { state.app.extension_action(aster_core::extensions::Action::Notify(text)); }
            match ready.take() {
                Ok(spawned) => {
                    ready.terminal.lock().set_image_shell_pid(spawned.pty.pid());
                    let hosted = spawned.pty.host_session_id();
                    if !reattached { state.app.set_pane_host_id(pane, hosted); }
                    if let Some(dir) = ready.missing_folder.take() { state.app.start_folder_missing(pane, &dir); }
                    let mut repaint_at = None;
                    if let Some((replay, size)) = ready.replay.take() {
                        if replay.mode().contains(aster_vt::TermMode::ALT_SCREEN) { repaint_at = Some(size); }
                        ready.terminal.lock().replace_with_replay(replay);
                    } else {
                        clear_on_connect(&ready.terminal, ready.clear, self.waker.clone())();
                    }
                    let start = self.session_start(id, pane);
                    let Some(session) = self.try_session(start, spawned, ready.terminal.clone(), reattached) else { continue };
                    if let Some(host) = hosted.filter(|_| reattached) {
                        for (&window, state) in &mut self.windows {
                            crate::local_spawn::claim_host(&mut state.app, (window == id).then_some(pane), host);
                        }
                    }
                    if let Some((cols, rows)) = pending.size.or(hosted.map(|_| ready.size)) {
                        if repaint_at == Some((cols, rows)) { session.pty.force_resize(cols, rows); }
                        else { session.pty.resize(cols, rows); }
                    }
                    if let Some(state) = self.windows.get_mut(&id) { state.app.set_pane_pid(pane, session.pty.pid()); }
                    for input in pending.drain_input() {
                        session.input(input);
                    }
                    self.sessions.insert((id, pane), session);
                }
                Err(error) => {
                    state.app.set_pane_host_id(pane, None);
                    tracing::error!("local shell: {error}");
                    state.app.spawn_failed(pane, &error.localized());
                }
            }
        }
    }

    fn drain_exits(&mut self) {
        self.drain_local_spawns();
        while let Ok((wid, pane, session, note)) = self.note_rx.try_recv() {
            let wid = self.pane_owner(wid, pane);
            if self.sessions.get(&(wid, pane)).is_none_or(|current| current.id() != session) { continue; }
            if let Some(s) = self.windows.get_mut(&wid) {
                let note = match note {
                    crate::session::SessionEvent::Transfer(note) => note,
                    crate::session::SessionEvent::InputFailed(kind) => {
                        use aster_core::i18n::{t, tf};
                        let target = t("Input mode");
                        let message = match kind {
                            std::io::ErrorKind::PermissionDenied => tf("{target}: permission denied", &[("target", target)]),
                            _ => format!("{target} · {}", t("Disconnected")),
                        };
                        s.app.extension_action(aster_core::extensions::Action::Notify(message.clone()));
                        if let Some(terminal) = s.app.terminal(pane) {
                            terminal.lock().feed(format!("\r\n\x1b[0;2m[{message}]\x1b[0m\r\n").as_bytes());
                        }
                        continue;
                    }
                };
                let state = match note {
                    crate::zmodem::Note::AwaitingFiles => aster_core::app::PaneTransfer::AwaitingFiles,
                    crate::zmodem::Note::Incoming => aster_core::app::PaneTransfer::Incoming,
                    crate::zmodem::Note::Running => aster_core::app::PaneTransfer::Running,
                    crate::zmodem::Note::Ended => aster_core::app::PaneTransfer::None,
                };
                s.app.transfer_offered(pane, state);
            }
        }
        for _ in 0..self.file_rx.len() {
            let Ok((original, pane, source, delivery)) = self.file_rx.try_recv() else { break };
            let wid = self.pane_owner(original, pane);
            if wid != original { self.waker.wake_window(wid); }
            let (reply, _lease) = match delivery.take() {
                crate::remote::Update::Exit(exit) => {
                    let _ = self.exit_tx.send(exit);
                    continue;
                }
                crate::remote::Update::Event(event) => {
                    if self.remotes.get(&(wid, pane)).is_some_and(|remote| remote.input.same_channel(&source)) {
                        if let Some(state) = self.windows.get_mut(&wid) { state.app.ssh_event(pane, event); }
                    }
                    continue;
                }
                crate::remote::Update::File(reply) => (reply, None),
                crate::remote::Update::Read(answer) => answer.take(),
            };
            let remote = self.remotes.get(&(wid, pane));
            let destination = crate::remote::reply_window(wid, remote.map(|r| &r.input), &source, &reply, |target| {
                let owner = self.pane_owner(wid, target);
                self.windows.get(&owner)?.app.terminal(target).map(|_| owner)
            });
            if let Some(id) = destination.filter(|&id| id != wid) { self.waker.wake_window(id); }
            if let Some(state) = destination.and_then(|id| self.windows.get_mut(&id)) {
                if let aster_core::files::FileReply::Editing { id, local } = reply {
                    let previous = state.app.take_effects();
                    if !previous.is_empty() { state.queued.push_back((previous, None)); }
                    state.app.files_reply(pane, aster_core::files::FileReply::Editing { id, local: local.clone() });
                    let mut effects = state.app.take_effects();
                    if let Some(remote) = remote {
                        remote.hand_over::<P>(id, local, &self.config.terminal.file_editor, &mut effects, self.store_events.edit_reply(wid));
                    }
                    if !effects.is_empty() { state.queued.push_back((effects, None)); }
                } else {
                    state.app.files_reply(pane, reply);
                }
            }
        }
        while let Ok((wid, pane, session, code)) = self.exits.try_recv() {
            let wid = self.pane_owner(wid, pane);
            let Some(current) = self.sessions.get(&(wid, pane)) else { continue };
            if !self.tasks.exit(pane, Some(current.id()), session) { continue; }
            self.scans.cancel((wid, pane));
            if current.connection.as_ref().is_some_and(crate::session::ConnectionNotice::take) {
                if let Some(state) = self.windows.get_mut(&wid) { state.app.group_result(pane, true); }
            }
            if let Some(host) = current.pty.lost_host_session() {
                if let Some(session) = self.sessions.remove(&(wid, pane)) { session.abandon_transfer(); }
                if let Some(state) = self.windows.get_mut(&wid) {
                    use aster_core::i18n::t;
                    state.app.spawn_failed(pane, &format!("{} #{host} · {} → {} → {}", t("Disconnected"), t("Sessions"), t("Detached shells"), t("Resume")));
                }
                continue;
            }
            if let Some(state) = self.windows.get_mut(&wid) {
                state.app.set_pane_host_id(pane, None);
                if let Some(message) = self.serials.get(&(wid, pane)).and_then(crate::serial::Serial::take_overrun) {
                    state.app.extension_action(aster_core::extensions::Action::Notify(message));
                }
            }
            use aster_core::profile::OnExit;
            let policy = self.windows.get(&wid).and_then(|s| s.app.pane_exit_policy(pane));
            let manual_retry = matches!(policy, Some(OnExit::Auto | OnExit::Inherit)) && self.serials.get_mut(&(wid, pane)).is_some_and(|s| s.disconnected(code));
            if let Some(session) = self.sessions.remove(&(wid, pane)).filter(|_| manual_retry || policy == Some(OnExit::Reconnect)) {
                session.abandon_transfer();
            }
            self.remotes.remove(&(wid, pane));
            self.relocate_access(wid, pane, None);
            if manual_retry {
                if let Some(state) = self.windows.get_mut(&wid) {
                    crate::serial::prepare_retry_prompt(&mut state.app, pane);
                }
                continue;
            }
            self.serials.remove(&(wid, pane));
            if let Some(s) = self.windows.get_mut(&wid) {
                s.app.exited(pane, code);
            }
        }
    }
}

impl<P: Platform> WindowHandler<P::Windows> for Handler<P> {
    fn notification_window(&mut self, original: WindowId, target: aster_core::notifications::Target, consume: bool) -> Option<WindowId> {
        self.notifications.resolve(original, target, consume, |pane| {
            self.windows.iter().find_map(|(&id, state)| state.app.terminal(pane).map(|_| id))
        }, |key| {
            self.windows.iter().find_map(|(&id, state)| state.app.cli_target(key, true).then_some(id))
        })
    }

    fn tray_enabled(&self) -> bool {
        self.config.appearance.tray && !self.restarting && !self.installation_quit
    }

    fn confirming_close(&self, window: &Win<P>) -> bool {
        self.windows.get(&window.id()).is_some_and(|s| s.app.close_confirm().is_some())
    }

    fn quitting(&mut self, quitting: bool) {
        if quitting && !self.closing_session {
            self.save_session();
        }
        if !quitting && !self.windows.is_empty() { self.final_save = None; }
        self.closing_session = quitting;
    }

    fn take_session_save(&mut self) -> Option<std::sync::mpsc::Receiver<()>> { self.session_save.take() }

    fn background_woken(&mut self) -> bool {
        self.drain_queries(None);
        self.drain_exits();
        self.drain_store();
        self.drain_updates();
        if self.launches.collect() == Admission::Quit {
            self.quit_for_installation();
            return false;
        }
        if self.restarting || self.restart_preparing || self.installation_quit { return false; }
        self.launches.queue_background() || !self.waiting_queries.is_empty() || self.launches.startup.as_ref().is_some_and(|r| r.command == crate::cli::Command::Window)
    }

    fn background_hotkey(&self) -> Option<(aster_core::input::Key, aster_core::input::Mods)> {
        Chord::parse(&self.config.appearance.global_hotkey).map(|chord| (chord.key, chord.mods))
    }

    fn created(&mut self, window: &Win<P>, restored: bool) -> StartState {
        self.created_for(window, restored, None)
    }

    fn open_failed(&mut self, request: Option<aster_platform::OpenId>) {
        if let Some(id) = request {
            if let Some(job) = self.window_content.take(id) { self.reject_open(job); }
        } else if self.windows.is_empty() {
            self.launches.startup = None;
            self.waiting_queries.drain(..).for_each(crate::window_requests::fail_query);
        }
    }

    fn created_for(&mut self, window: &Win<P>, restored: bool, request: Option<aster_platform::OpenId>) -> StartState {
        let job = request.and_then(|id| self.window_content.take(id));
        if request.is_some() && (job.is_none() || self.config_startup == ConfigStartup::Prompt) {
            if let Some(job) = job { self.reject_open(job); }
            window.close();
            return StartState::Normal;
        }
        let mut text = match P::text() {
            Ok(t) => t,
            Err(e) => {
                tracing::error!("text backend: {e}");
                if let Some(job) = job { self.reject_open(job); } else { self.open_failed(None); }
                window.close();
                return StartState::Normal;
            }
        };
        let home = P::home_dir().map(|p| p.to_string_lossy().into_owned());
        let flow = crate::session::OutputFlow::for_window(window.id(), self.waker.clone());
        text.set_font_waker(flow.wake.clone());
        let mut app = App::new(self.config.clone(), self.profiles.clone(), window.is_dark_mode(), home, flow.wake.clone());
        app.set_primary_selection_enabled(Win::<P>::USES_PRIMARY_SELECTION);
        app.local_hms = P::local_hms;
        app.offered_grants = self.offered_grants.clone();
        if crate::safe_mode() {
            app.notify_safe_mode();
        }
        app.share_window_ids(self.pane_ids.clone(), self.transfer_ids.clone());
        app.set_extensions(self.installed_extensions.clone());
        app.set_ssh_algorithm_catalog(aster_ssh::algorithm_catalog());
        app.set_restart_baseline(self.restart_baseline.clone());
        if let Some((monospace, all)) = &self.font_families {
            app.set_font_families(monospace.clone(), all.clone());
        }
        let (w, h) = window.size();
        app.set_viewport(w, h, window.scale());
        app.set_ssh(self.sources.system_ssh.clone());
        app.set_config_path(self.config_path.as_ref().map(|p| p.to_string_lossy().into_owned()));
        if let Some(installed) = self.launcher_installed {
            app.set_launcher_installed(installed);
        }
        app.set_start_menu_shortcut(self.start_menu_shortcut);
        app.set_installation(self.installation);
        app.set_tray_supported(P::TRAY_SUPPORTED);
        app.set_default_terminal_state(self.default_terminal);
        app.set_system_language(&P::ui_language());
        app.warn_read_only_config();
        app.set_config_status(self.writes.status());
        app.vault_state(self.vault_view.clone());
        app.set_sync_view(self.sync_view.clone());
        app.set_config_encrypted(self.config.vault.encrypt_config || self.config_startup != ConfigStartup::Ready);
        app.set_local_hostname(self.local_hostname.clone());
        let folder_waker = self.waker.clone();
        let copy_events = self.store_events.clone();
        let owner = window.id();
        window.set_clipboard_failure(Arc::new(move || copy_events.post(StoreEvent::ClipboardFailed(owner))));
        app.set_clipboard_queue(window.clipboard_queue());
        app.set_folder_queue(self.local_spawns.folder_queue(crate::process_folder::fresh::<P>, Arc::new(move || folder_waker.wake())));
        install_close_probe(&mut app, Arc::new(P::probe_children));
        app.set_can_elevate(P::can_elevate());
        app.set_recent(self.recent.clone());
        let first = self.windows.is_empty();
        let warn = first && self.geometry_window.is_none();
        if first { self.geometry_window = Some(window.id()); }
        if warn {
            if let Some(text) = self.session_destination.as_ref().and_then(|d| d.warning()) {
                app.warn_session_recovery(text);
            }
        }
        let mut hidden = false;
        let mut pane_move = None;
        let mut launch = None;
        if first && job.is_none() && self.waiting_queries.first().is_some_and(|q| matches!(serde_json::from_str(&q.request),
            Ok(crate::cli::Query::Forward { request: crate::cli::Request { command: crate::cli::Command::Window, .. }, .. }))) {
            launch = Some(self.waiting_queries.remove(0));
        }
        if self.config_startup == ConfigStartup::Prompt {
            app.prompt_config_unlock();
            if !self.waiting_queries.is_empty() { self.waker.wake(); }
        } else {
            let (saved, request) = if first && job.is_none() { self.take_window_startup() } else { (None, None) };
            hidden = request.as_ref().is_some_and(|r| r.command == crate::cli::Command::Hidden);
            let content = job.map(|job| job.content);
            match content {
                Some(WindowContent::Forwarded(message)) => {
                    populate_window(&mut app, saved, first, request, std::mem::take(&mut self.first_run), QueuedLaunch::None);
                    launch = Some(message);
                }
                Some(WindowContent::Restore(saved)) => populate_window(&mut app, Some(*saved), false, None, false, QueuedLaunch::None),
                Some(WindowContent::Pane(source, pane)) => pane_move = Some((source, pane)),
                Some(WindowContent::Profile(profile)) => app.open_tab(*profile),
                Some(WindowContent::Snapshot(name, window)) => app.open_snapshot_tabs(&name, window.tabs),
                _ => {
                    let queued = if first && launch.is_none() { QueuedLaunch::take(&mut self.waiting_queries, request.as_ref()) } else { QueuedLaunch::None };
                    populate_window(&mut app, saved, first, request, std::mem::take(&mut self.first_run), queued);
                }
            }
        }
        if let Some(notice) = self.crash.take() { app.crash_notice(notice.report, notice.offer_safe_mode); }
        let dark = app.is_dark();
        window.set_dark(dark);
        let mut gfx = Gfx::new(text, ATLAS);
        let mut start = StartState::Normal;
        if !restored && self.dock_spec().is_none() && self.config_startup == ConfigStartup::Ready {
            if !capturing() || std::env::var_os("ASTER_CAPTURE_SIZE").is_none() {
                if let Some((w, h)) = app.initial_client_size(&mut gfx) { window.set_client_size(w, h); }
            }
            if !capturing() { start = self.config.window.start_state; }
            app.set_fullscreen(start == StartState::FullScreen);
        }
        match crate::background::png(std::io::Cursor::new(include_bytes!("../../../assets/aster-128.png"))) {
            Ok(icon) => gfx.add_image(aster_core::settings::APPLICATION_ICON, icon.size[0], icon.size[1], icon.rgba),
            Err(error) => tracing::error!(%error, "Could not decode the application icon"),
        }
        if self.windows.is_empty() { self.final_save = None; }
        self.windows.insert(window.id(), State { app, imports: crossbeam_channel::bounded(0), pastes: Default::default(), queued: VecDeque::new(), preview: None, flow, output: HashMap::new(), gfx, renderer: None, surface: Default::default(), activate_after_move: false, views: Default::default(), archive: Default::default(), quake: Default::default() });
        if let Some(message) = launch {
            let _ = message.reply.send(Ok(String::new()));
        }
        if let Some((source, pane)) = pane_move {
            if !self.move_window_pane(source, window.id(), pane) { self.windows.get_mut(&window.id()).unwrap().app.open_default_tab(); }
        }
        if first && self.config_startup != ConfigStartup::Prompt {
            self.open_pending_windows(window, dark, !hidden);
            self.applied = Default::default();
            self.waker.wake();
            self.apply_window_prefs(window);
            self.refresh_jump_list();
            if self.config.system.url_scheme || !capturing() {
                self.set_url_scheme(self.config.system.url_scheme);
            }
            if self.config.system.explorer_menu || cfg!(target_os = "linux") {
                self.apply_explorer_menu(self.config.system.explorer_menu);
            }
        }
        window.request_redraw();
        start
    }

    fn event(&mut self, window: &Win<P>, event: Event) {
        if self.restarting { return; }
        if matches!(event, Event::AccessibilityRefresh) {
            if let Some(state) = self.windows.get_mut(&window.id()) {
                if publish_accessibility(window, || state.app.accessibility_tree()) { window.request_redraw(); }
            }
            return;
        }
        let maintain = maintain_sessions(&event);
        let refresh_accessibility = matches!(event, Event::Focus(_) | Event::Accessibility(_));
        if matches!(event, Event::NotificationClicked(_)) {
            self.quake_visibility(window, true);
        }
        if matches!(event, Event::Focus(true)) {
            self.last_focused = Some(window.id());
            self.reload_config(false);
            if let Err(crossbeam_channel::TrySendError::Disconnected(())) = self.profile_files.try_send(()) {
                tracing::error!("profile file worker stopped");
            }
            if self.windows.keys().min() == Some(&window.id()) {
                self.apply_window_prefs(window);
            }
        }
        if matches!(event, Event::GlobalHotkey) { self.toggle_window(window); return; }
        if matches!(event, Event::Focus(false)) && self.config.appearance.dock_hide_on_blur && self.dock_spec().is_some() && self.windows.keys().min() == Some(&window.id()) {
            self.quake_visibility(window, false);
        }
        if matches!(event, Event::SessionEnding) {
            self.stop_forwarding();
            if !self.closing_session { self.save_session(); }
            self.closing_session = true;
        }
        if let Some(s) = self.windows.get_mut(&window.id()) {
            if matches!(event, Event::Resized { .. }) {
                s.app.set_fullscreen(window.is_fullscreen());
            }
            if matches!(event, Event::Timer) {
                s.surface.on_timer(std::time::Instant::now(), |ms| window.set_timer(ms), || window.request_redraw());
                s.quake.advance(window, s.app.animations(), s.app.clock());
            }
            if matches!(event, Event::Focus(true)) && s.surface.shown() {
                window.request_redraw();
            }
            s.app.on_event(event);
            if refresh_accessibility { publish_accessibility(window, || s.app.accessibility_tree()); }
        }
        self.apply(window, maintain);
    }

    fn hit_test(&mut self, window: &Win<P>, x: f32, y: f32) -> HitArea {
        self.windows.get(&window.id()).map_or(HitArea::Client, |s| s.app.hit_test(x, y))
    }

    fn redraw(&mut self, window: &Win<P>) {
        let id = window.id();
        if !window.can_draw() {
            if let Some(state) = self.windows.get_mut(&id) {
                state.flow.set_drawable(false);
                self.idle_uploads.hidden(id, &mut state.gfx.uploads);
            }
            return;
        }
        let Some(s) = self.windows.get_mut(&id) else { return };
        let (w, h) = window.size();
        let create = || {
            let _span = tracing::info_span!("rendering", requested_software = self.software_rendering).entered();
            Self::device(&mut self.device, self.software_rendering).and_then(|device| P::Renderer::new(device, window, ATLAS))
        };
        match prepare_frame(&mut s.surface, &mut s.renderer, &mut s.app, &mut s.gfx, create, (w, h, window.scale(), window.is_maximized())) {
            Ok(true) => {}
            Ok(false) => return,
            Err(error) => {
                self.surface_failure(window, error);
                return;
            }
        }
        publish_accessibility(window, || s.app.accessibility_tree());
        let renderer = s.renderer.as_mut().expect("renderer");
        renderer.resize(w, h);
        for (slot, offset) in &s.gfx.uploads.rects {
            let len = (slot.w * slot.h * 4) as usize;
            renderer.upload(*slot, &s.gfx.uploads.data[*offset..*offset + len]);
        }
        s.gfx.dl.full_damage |= !s.gfx.uploads.rects.is_empty();
        self.idle_uploads.submitted(id, &mut s.gfx.uploads);
        match renderer.render(&s.gfx.dl) {
            Ok(()) => s.flow.frame_drawn(),
            Err(RenderError::DeviceLost) => {
                tracing::warn!("graphics device lost");
                s.renderer = None;
                crate::graphics_device::forget_lost(&mut self.device, P::Renderer::device_lost);
                window.request_redraw();
            }
            Err(RenderError::Other(e)) => tracing::error!("render: {e}"),
        }
        self.apply(window, true);
    }

    fn before_wait(&mut self, now: std::time::Instant) -> Option<std::time::Instant> {
        if let Some((cause, exe, deadline)) = self.restart_wait.take() {
            if !self.resuming_shells() {
                self.prepare_restart_session(cause, exe);
            } else if now >= deadline {
                self.restart_error(cause, aster_core::session_manager::resume_timeout());
            } else {
                self.restart_wait = Some((cause, exe, deadline));
            }
        }
        if self.checkpoint_schedule.due(now) { self.checkpoint_session(); }
        if self.writes.retry_due(now) { self.retry_settings(); }
        let idle = self.idle_uploads.expire(now, |id| {
            if let Some(state) = self.windows.get_mut(&id) { state.gfx.uploads.release_idle(); }
        });
        self.checkpoint_schedule.deadline().into_iter().chain(idle).chain(self.restart_wait.as_ref().map(|wait| wait.2)).chain(self.writes.retry_at()).min()
    }

    fn before_wake(&mut self) {
        if self.installation_quit { return; }
        self.drain_updates();
        if self.restarting { return; }
        self.drain_store();
        if !self.restarting { self.drain_exits(); }
    }

    fn effects_ready(&mut self, window: &Win<P>) {
        if self.installation_quit || self.restarting { return self.close_window(window); }
        self.apply(window, false);
    }

    fn woken(&mut self, window: &Win<P>) {
        if self.installation_quit || self.restarting { return self.close_window(window); }
        if self.startup_config.as_ref().is_some_and(|(id, _)| *id == window.id()) {
            if let Some((_, config)) = self.startup_config.take() {
                self.finish_config_start(window, Some(*config));
            }
        }
        if self.window_prefs_dirty && self.windows.keys().min() == Some(&window.id()) {
            self.window_prefs_dirty = false;
            self.apply_window_prefs(window);
        }
        self.drain_requests(window);
        if self.installation_quit {
            return self.close_window(window);
        }
        if let Some(s) = self.windows.get_mut(&window.id()) {
            if std::mem::take(&mut s.activate_after_move) { window.activate(); }
            s.app.woken();
        }
        if cfg!(windows) && self.request_target() == Some(window.id())
            && self.windows.get(&window.id()).and_then(|s| folder_candidate(&s.app, &self.recent_folders))
                .is_some_and(|folder| aster_core::jump_list::remember_folder(&mut self.recent_folders, &folder))
        {
            self.refresh_jump_list();
        }
        self.apply(window, true);
    }

    fn destroyed(&mut self, window: &Win<P>) {
        let id = window.id();
        let keep = if self.restarting {
            self.restart_revision.take_confirmed(id)
        } else { Default::default() };
        if self.retry_save {
            self.save_session();
        }
        let primary = self.windows.keys().min() == Some(&id);
        self.scans.close_window(id);
        self.history_jobs.close(id);
        self.search_requests.cancel(id);
        self.local_spawns.cancel_window(id, &keep);
        if let Some(mut s) = self.windows.remove(&id) {
            if !self.windows.is_empty() && !self.restarting && self.config.terminal.remember_closed_tabs {
                self.retired.retain(s.app.take_closing_snapshot().unwrap_or_else(|| s.app.session_snapshot()));
            }
            s.app.close_all();
            for e in s.queued.into_iter().flat_map(|(effects, _)| effects).chain(s.app.take_effects()) {
                if let Effect::Kill { pane, host_id } = e {
                    self.stop_session(id, pane, host_id, keep.contains(&pane));
                }
            }
        }
        self.vault_access.remove(&id);
        self.remotes.retain(|(w, _), _| *w != id);
        self.serials.retain(|(w, _), _| *w != id);
        let remaining: Vec<_> = self.sessions.keys().filter_map(|&(w, pane)| (w == id).then_some(pane)).collect();
        for pane in remaining { self.stop_session(id, pane, None, keep.contains(&pane)); }
        self.sync_sleep_guard();
        self.checkpoint_schedule = Default::default();
        self.checkpoint_session();
        if self.windows.is_empty() { self.closing_session = false; }
        else if primary && !self.restarting && !self.installation_quit {
            self.window_prefs_dirty = true;
            self.waker.wake();
        }
    }
}

fn prepare_frame<B: TextBackend, R, E>(
    surface: &mut crate::render_state::Retry, renderer: &mut Option<R>, app: &mut App, gfx: &mut Gfx<B>,
    create: impl FnOnce() -> Result<R, E>, viewport: (u32, u32, f32, bool),
) -> Result<bool, E> {
    if !surface.ready() { return Ok(false); }
    if renderer.is_none() {
        *renderer = Some(create()?);
        surface.restored();
        gfx.reset_atlas();
    }
    let (width, height, scale, maximized) = viewport;
    app.set_viewport(width, height, scale);
    app.frame(gfx, maximized);
    Ok(true)
}

#[cfg(test)]
pub(crate) use tests::Font;

fn folder_candidate(app: &App, folders: &[String]) -> Option<String> {
    let pane = app.cli_focused_id()?;
    let profile = app.pane_profile_id(pane)?;
    if !app.pane_allows_output_stream(pane) || profile.starts_with("ssh:") || profile.starts_with("local:wsl") { return None; }
    if let Some(first) = folders.first() {
        let terminal = app.terminal(pane)?;
        #[cfg(test)]
        tests::FOLDER_LOCKS.set(tests::FOLDER_LOCKS.get()+1);
        let terminal = terminal.lock();
        let normalize = |b: u8| if b == b'/' { b'\\' } else { b.to_ascii_lowercase() };
        let cwd = terminal.cwd()?.trim_end_matches(['/', '\\']);
        if cwd.bytes().map(normalize).eq(first.trim_end_matches(['/', '\\']).bytes().map(normalize)) { return None; }
    }
    app.reported_local_cwd()
}

#[cfg(test)]
#[path = "../test/handler.rs"]
mod tests;
