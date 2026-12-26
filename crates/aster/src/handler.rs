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

mod effects;
mod events;
mod launch;
mod output;
mod reads;
mod replies;
mod restart;
mod sessions;
mod settings;
mod system;
mod vault;
mod window;

use events::*;
use launch::*;
use vault::*;

pub(crate) const ATLAS: u32 = 4096;

type RemoteInput = tokio::sync::mpsc::UnboundedSender<aster_ssh::console::Input>;
type RemoteFile = (WindowId, PaneId, RemoteInput, crate::remote::Delivery);

type Win<P> = <<P as Platform>::Windows as WindowSystem>::Window;
type Device<P> = <<P as Platform>::Renderer as Renderer>::Device;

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

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConfigStartup {
    Ready,
    Prompt,
    Skipped,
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

impl<P: Platform> Handler<P> {
    pub fn new(dir: Option<&Path>, config: Config, waker: <P::Windows as WindowSystem>::Waker, encrypted: bool, first_run: bool, extension_startup: crate::crash::ExtensionStartup, remove_old_copies: impl FnOnce() + Send + 'static) -> std::io::Result<(Self, Workers)> {
        let (paste_images, paste_shutdown) = crate::paste_image::Worker::start(remove_old_copies)?;
        let mut sources = crate::profile_sources::Sources::new(P::shells(), P::ssh_command());
        if let Some((_, command)) = sources.switch(config.ssh.client) {
            sources.ssh = crate::ssh_profiles::discover::<P>(&command, dir);
        }
        sources.serial = crate::serial::profiles(crate::serial::ports());
        let mut profile_files = crate::profile_files::ProfileFiles::default();
        let profile_dir = dir.map(|dir| dir.join("profiles.d"));
        sources.files = profile_files.load(profile_dir.as_deref());
        let profiles = sources.profiles();
        for error in &profile_files.errors {
            tracing::warn!("profiles.d: {error}");
        }
        let (exit_tx, exits) = unbounded();
        let (file_tx, file_rx) = crossbeam_channel::bounded(crate::remote::MAX_DELIVERIES);
        let (note_tx, note_rx) = unbounded();
        let (local_spawns, local_worker) = crate::local_spawn::LocalSpawns::new()?;
        let config_path = dir.map(|dir| dir.join("config.toml"));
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
        let (history_jobs, history_worker) = crate::command_history::start(dir.map(|dir| dir.join("history.jsonl")), move |reply| history_events.post(StoreEvent::History(reply)))?;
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
        let (session_destination, saved) = if let Some(path) = dir.map(|dir| dir.join("session.json")).filter(|_| !capturing()) {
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

    fn request_target(&self) -> Option<WindowId> {
        self.last_focused.filter(|id| self.windows.contains_key(id)).or_else(|| self.windows.keys().min().copied())
    }
}

#[cfg(test)]
pub(crate) use tests::Font;

#[cfg(test)]
#[path = "../test/handler.rs"]
mod tests;
