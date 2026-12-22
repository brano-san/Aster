use crate::config::{Bell, Config, CursorStyle, LinkModifier, RightClick, SchemeMode};
use crate::input::{CursorIcon, Event, HitArea, Key, Mods, MouseButton, Preedit};
use crate::keymap::{Action, Chord, Keymap, Outcome};
use crate::keys::{encode_alt_char, encode_key, encode_mouse, paste_bytes_with_controls, MouseAction};
use crate::overlay::{Overlay, OverlayKind, Pick};
use crate::panes::{neighbor, Axis, Layout, Node, PaneId, Side};
use crate::profile::{ExitDecision, OnExit, Profile};
use crate::settings::Scrollbar;
use crate::theme::Theme;
use crate::view::{self, Chrome};
use aster_gfx::render::Rect;
use aster_vt::schemes::{self, Scheme};
use aster_vt::{CursorShape, FairMutex, Options, Palette, Scroll, SelectionType, Size, TermMode, Terminal, VtEvent};
pub use aster_vt::{Progress, ProgressState};
use std::collections::{BTreeMap, HashMap};
use crate::terminal_events::{Queue, Route as EventRoute};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub type Shared = Arc<FairMutex<Terminal>>;
pub type Wake = Arc<dyn Fn() + Send + Sync>;
pub type ChildrenBatchProbe = Arc<dyn Fn(&[u32]) -> std::io::Result<Vec<String>> + Send + Sync>;

pub use crate::cursor_motion::BLINK;
const BELL_FLASH: Duration = Duration::from_millis(150);
const RECONNECT_DELAY: Duration = Duration::from_secs(1);
const CONSOLE_CLEAR_SCREEN_KEY: &[u8] = b"\x1b[17;29;0;1;8;1_\x1b[76;38;108;1;8;1_\x1b[76;38;108;0;8;1_\x1b[17;29;0;0;0;1_";
pub(crate) const CLOSED_TABS: usize = 10;
pub(crate) const SETTINGS_PANE: PaneId = PaneId::MAX;

pub const TAB_COLORS: [(&str, &str); 9] = [("No color", ""), ("Red", "#E5534B"), ("Orange", "#E0823D"), ("Yellow", "#D4B13B"), ("Green", "#57AB5A"), ("Teal", "#39B6A8"), ("Blue", "#4C8DF6"), ("Purple", "#9D6CE0"), ("Pink", "#D9619F")];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Broadcast {
    Tab,
    AllTabs,
}
pub(crate) const TOAST: Duration = Duration::from_millis(1200);
const BELL_GAP: Duration = Duration::from_millis(250);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launch {
    pub delegation: Option<String>,
    pub elevated: bool,
    pub ssh: Option<String>,
    pub ssh_options: Option<Box<crate::profile::SshOptions>>,
    pub serial: Option<String>,
    pub socket: Option<String>,
    pub stream: Option<crate::profile::Stream>,
    pub clear_after_connect: Option<bool>,
    pub command: String,
    pub args: Vec<String>,
    pub cwd: Option<String>,
    pub env: BTreeMap<String, String>,
    pub local_environment: Option<Box<crate::environment::LocalEnvironment>>,
    pub private: bool,
    pub cols: u16,
    pub rows: u16,
}

impl Launch {
    fn needs_port(&self) -> bool {
        self.serial.as_deref().is_some_and(|s| {
            let spec = s.trim_start();
            spec.is_empty() || spec.starts_with([':', ','])
        })
    }

    pub(crate) fn waiting_for_serial(&self) -> bool {
        self.needs_port() || self.baud_placeholder().is_some()
    }

    pub(crate) fn baud_placeholder(&self) -> Option<usize> {
        let head = self.serial.as_deref()?.split(',').next()?.trim_end();
        let (_, baud) = head.rsplit_once(':')?;
        (baud.trim_start() == "?").then(|| head.len() - 1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SerialControl {
    Baud(u32),
    Break,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PaneTransfer {
    #[default]
    None,
    AwaitingFiles,
    DebugPath { fixture: bool },
    Incoming,
    Running,
}

pub enum Effect {
    Spawn { pane: PaneId, launch: Launch, terminal: Shared, reconnecting: bool },
    RefreshContainers,
    ListSerialPorts(PaneId),
    SerialControl { pane: PaneId, control: SerialControl },
    Write { pane: PaneId, origin: Option<PaneId>, bytes: Vec<u8> },
    DiscardPendingInput(PaneId),
    StreamPaste { pane: PaneId, origin: PaneId, job: crate::paste_stream::PasteJob },
    Resize { pane: PaneId, cols: u16, rows: u16 },
    Kill { pane: PaneId, host_id: Option<u64> },
    SetClipboard(String),
    SetPrimarySelection(String),
    RequestPrimaryPaste(crate::input::PasteTarget),
    SetClipboardHtml { text: String, html: String },
    ProjectCommands(u64, crate::project_commands::Request),
    AppendHistory(crate::command_history::Entry),
    ManagedSessions { request: u64, kill: Option<u64> },
    CrashSafeMode(bool),
    CopyCrashReport(std::path::PathBuf),
    LocalSessionInfo(PaneId),
    RemoteShell { pane: PaneId, command: aster_proto::remote_shell::Command },
    ReadHistory(u64),
    RequestVaultPaste(u64),
    RequestConfigPaste(u64),
    RequestTargetedPaste(crate::input::PasteTarget),
    ListFontFaces(String),
    SaveState { pane: PaneId, text: String },
    CopyRawOutput(PaneId),
    TypeSecret { pane: PaneId, entry: crate::settings::VaultEntry, enter: bool, request: u64 },
    ExportInspection { source: PaneId, viewer: PaneId },
    ForegroundChild { request: u64, pid: u32 },
    LoadDebug { source: crate::debug_output::Source, size: Size, options: Options },
    SaveConfig(String),
    SaveSchemeChange { text: String, old: String, new: Option<String> },
    ConfigSync(crate::sync::Operation),
    SetSyncToken { url: String, token: String },
    SaveRawConfig { text: String, expected: Option<String> },
    Restart,
    Open(String),
    OpenText { name: String, text: String },
    WorkspaceRoot(PaneId, String),
    ListPaneWindows(PaneId),
    MovePaneWindow { pane: PaneId, target: Option<u64>, point: Option<(i32, i32)> },
    LayoutWorktree(Box<crate::layout_start::Worktree>),
    ApplyEnvSet { pane: PaneId, generation: u64, shell: crate::env_sets::Shell, set: crate::env_sets::Set },
    FindExecutable { pane: PaneId, generation: u64, seq: u64, word: String },
    GitStatus { pane: PaneId, dir: String, request: u64 },
    TerminalImport { id: u64, request: crate::terminal_import::Request },
    ReadSchemeFiles { paths: Vec<String> },
    ReadGit { pane: PaneId, version: u64, job: crate::git_diff::Job },
    ViewFile { path: std::path::PathBuf, target: Option<PaneId> },
    OpenOutputPath { viewer: bool, target: String, reported_cwd: Option<String>, initial_cwd: Option<String>, pid: Option<u32>, editor: String },
    SearchSessions(crate::search_sessions::Request),
    FindFile(crate::file_finder::Work),
    SearchPane(crate::search::Request),
    OpenLog,
    DiagnosticsReport,
    StartMenuShortcut(bool),
    InstallForUser,
    DefaultTerminal(bool),
    SaveOutput { pane: PaneId },
    SaveFixture { pane: PaneId },
    SessionLog(PaneId, Option<crate::logging::Job>),
    LogMask(Option<Arc<crate::secret_mask::Patterns>>),
    ExportBuffer { pane: PaneId, text: String, archive: aster_vt::archive::Snapshot, patterns: Option<std::sync::Arc<crate::secret_mask::Patterns>> },
    ReadArchive { pane: PaneId, request: u64, line: usize, snapshot: Arc<aster_vt::archive::Snapshot> },
    RecentProfiles(Vec<String>),
    OpenConfigFile,
    RevealConfigFile,
    RevealFile(std::path::PathBuf),
    CheckConfigFile,
    OpenConfigFolder,
    ShowDefaultConfig,
    ApplicationsMenu(bool),
    Title(String),
    Cursor(CursorIcon),
    Minimize,
    MoveWindow,
    ToggleMaximize,
    ToggleWindow,
    ToggleFullscreen,
    WindowFrame(crate::config::WindowFrame),
    Close,
    Quit,
    NewWindow,
    NewProfileWindow(Box<Profile>),
    SaveAllWindowsSnapshot(String),
    OpenSnapshotWindow(String, crate::snapshots::SnapshotWindow),
    Timer(u32),
    Attention,
    Notify(crate::notifications::Notification),
    WithdrawNotification(u64),
    ProbeCommand { request: u64, pids: Vec<u32> },
    Beep,
    Surface { backdrop: crate::config::Backdrop, blur: f32 },
    LoadBackgroundImage { revision: u64, path: String },
    Progress(Option<Progress>),
    Files { pane: PaneId, request: crate::files::FileRequest },
    SendFiles { pane: PaneId, files: Vec<std::path::PathBuf> },
    CancelTransfer { pane: PaneId },
    AcceptTransfer { pane: PaneId },
    CheckSecret { pane: PaneId, key: String },
    FillSecret { pane: PaneId, key: String },
    SaveSecret { key: String, value: String },
    SshPassword { request: u64, destination: String, options: Box<crate::profile::SshOptions>, value: Option<String> },
    BrowseSshKeys { request: u64, directory: Option<std::path::PathBuf>, import: bool },
    SshInteractive { pane: PaneId, answer: aster_proto::ssh::InteractiveAnswer },
    SshHostKey { pane: PaneId, answer: aster_proto::ssh::HostKeyAnswer },
    SshForward { pane: PaneId, command: aster_proto::ssh_forward::Command },
    ImportSshIdentity { request: u64, path: std::path::PathBuf },
    VaultCreate { passphrase: String },
    VaultUnlock { passphrase: String },
    VaultLock,
    VaultChange { old: String, new: String },
    VaultErase { passphrase: Option<String> },
    VaultManage { action: crate::vault_settings::VaultAction, passphrase: Option<String>, request: u64 },
    UnlockConfig { request: u64, passphrase: String },
    CancelConfigUnlock,
    VaultAccessInput(Option<String>),
    ProtectConfig { request: u64, enabled: bool, passphrase: String },
    ImeArea(Rect),
    Update(crate::update::UpdateRequest),
    Extension(crate::extensions::Request),
}

fn effective_background_blur(appearance: &crate::config::Appearance) -> f32 {
    if appearance.opacity < 1.0 && appearance.background_blur > 0.0 {
        appearance.background_blur.min(1.0)
    } else {
        0.0
    }
}

pub(crate) struct Pane {
    pub(crate) group_report: Option<Box<crate::profile_group::Report>>,
    pub read_only: bool,
    pub(crate) sftp_transfers: Option<crate::files::TransfersPanel>,
    pub(crate) files_only: bool,
    pub terminal: Shared,
    pub(crate) decoration_text: crate::command_blocks::TextCache,
    pub(crate) row_cache: crate::row_cache::Cache,
    pub(crate) highlight_cache: crate::highlights::Cache,
    pub(crate) logging: bool,
    pub(crate) log_override: Option<bool>,
    pub(crate) log_serial: u64,
    pub(crate) on_ssh_connect: Option<String>,
    pub(crate) tab_rule: crate::tab_rules::PaneRules,
    pub(crate) screen_mask: crate::secret_mask::Screen,
    pub(crate) fixed_grid: bool,
    pub(crate) route: EventRoute,
    pub source_profile: Profile,
    pub highlight_rules: Vec<crate::highlights::Rule>,
    pub profile: Profile,
    pub title: Option<String>,
    pub name: Option<String>,
    pub exited: Option<Option<u32>>,
    pub pending: Option<Launch>,
    pub retry_launch: Option<Box<Launch>>,
    pub task_launch: Option<Box<Launch>>,
    pub task_paused: bool,
    pub(crate) folder: crate::folders::Folder,
    pub(crate) disconnected: bool,
    pub ssh_connecting: bool,
    pub(crate) ssh_retry: crate::ssh_status::Retry,
    pub(crate) reconnect_at: Option<Instant>,
    pub(crate) generation: u64,
    pub queued: Vec<u8>,
    pub queued_inputs: Vec<Effect>,
    pub paste_progress: std::collections::VecDeque<crate::paste_stream::Progress>,
    pub pid: Option<u32>,
    pub host_id: Option<u64>,
    pub restore_buffer: Option<Arc<[String]>>,
    pub size: Size,
    pub scroll_acc: f32,
    pub resize_until: Option<Instant>,
    pub seen: u64,
    pub activity_seq: u64,
    pub notes: crate::notifications::ProgramNotes,
    pub status: crate::pane_status::Status,
    pub command_started: Option<Instant>,
    pub command_seq: u64,
    pub(crate) layout_commands: Vec<String>,
    pub(crate) layout_due: Option<Instant>,
    pub(crate) correction: Option<crate::corrections::Offer>,
}

impl Pane {
    fn begin_generation(&mut self, pane: PaneId, options: Options, cwd: Option<String>) {
        self.cancel_layout_commands();
        self.correction = None;
        self.log_override = None;
        self.generation = self.generation.wrapping_add(1);
        let sink = App::terminal_sink(self.route.clone(), pane, self.generation);
        let terminal = self.terminal.lock().next_session(options, sink, cwd);
        self.terminal = Arc::new(FairMutex::new(terminal));
    }

    pub(crate) fn accepts_text(&self) -> bool {
        !self.profile.viewer && !self.files_only && self.reconnect_at.is_none() && !self.task_paused && !self.disconnected
    }

    pub(crate) fn reconnects_on_key(&self) -> bool {
        self.profile.ssh.is_some() && !self.profile.viewer && self.retry_launch.is_some() && self.task_launch.is_none()
            && self.profile.on_exit != OnExit::Reconnect
            && self.profile.ssh_options.as_ref().and_then(|o| o.remote_session) != Some(true)
            && matches!(self.exited, Some(None | Some(255)))
    }

    pub(crate) fn cwd_probe_pid(&self) -> Option<u32> {
        let local = self.profile.is_local() && !self.profile.id.starts_with("ssh:") && !self.profile.is_wsl();
        self.pid.filter(|&pid| pid != 0 && local && !self.profile.viewer && self.exited.is_none())
    }
}

pub(crate) struct Tab {
    pub key: u64,
    pub command_watch: crate::close::CommandWatch,
    pub output_watch: Option<u64>,
    pub activity: crate::notifications::Activity,
    pub pinned: bool,
    pub root: Node,
    pub focus: PaneId,
    pub zoomed: Option<PaneId>,
    pub title: Option<String>,
    pub color: Option<String>,
    pub layout_preset: Option<usize>,
}

impl Tab {
    pub(crate) fn new(root: Node, focus: PaneId) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self { key: NEXT.fetch_add(1, Ordering::Relaxed), root, focus, zoomed: None, title: None, color: None, layout_preset: None, pinned: false, command_watch: Default::default(), output_watch: None, activity: crate::notifications::Activity::new(Instant::now()) }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Drag {
    None,
    Pointer(crate::mouse_bindings::Press, Action),
    Select { pane: PaneId, button: MouseButton, open_link: bool, prompt_click: Option<(f32, f32)>, scroll: Option<crate::selection_scroll::SelectionScroll> },
    TerminalScrollbar { pane: PaneId, grab: f32 },
    Report { pane: PaneId, button: MouseButton },
    Splitter { path: Vec<bool>, axis: Axis, span: Rect },
    Tab { index: usize, start: (f32, f32), grab: (f32, f32), moved: bool },
    Pane { pane: PaneId, start: (f32, f32), moved: bool },
    Button(HitArea),
    TabClose(usize),
    TabProfiles,
    MoreTabs,
    SettingsButton,
    SidebarResize { width: f32 },
    SnippetResize,
    Plus,
    SettingsScrollbar { page: usize, grab: f32 },
    SettingsCard(usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Metrics {
    pub w: f32,
    pub h: f32,
    pub baseline: f32,
    pub px: f32,
}

pub struct App {
    pub local_hms: fn(u64) -> Option<[u16; 3]>,
    pub(crate) font_plan: std::sync::Arc<aster_gfx::font_plan::FontPlan>,
    pub(crate) macro_revision: u64,
    pub(crate) snapshot_revision: u64,
    pub(crate) config: Config,
    pub(crate) secret_patterns: Option<std::sync::Arc<crate::secret_mask::Patterns>>,
    pub(crate) last_mask_mode: crate::config::MaskSecrets,
    pub(crate) restart_baseline: crate::settings::RestartSettings,
    pub(crate) profiles: Vec<Profile>,
    detected: Vec<Profile>,
    pub(crate) schemes: &'static [Scheme],
    extension_color_schemes: Vec<(Scheme, String)>,
    scheme_preview: Option<(crate::settings_colors::SchemeTab, String)>,
    pub(crate) keymap: Keymap,
    pub(crate) chord_hint: crate::chord_hint::ChordHint,
    pub(crate) setting_tip: crate::settings::SettingTip,
    pub(crate) palette: Palette,
    pub(crate) background: crate::background::State,
    pub(crate) tab_matchers: Vec<crate::tab_rules::Matcher>,
    pub(crate) local_hostname: Option<String>,
    profile_palettes: std::cell::RefCell<HashMap<String, Palette>>,
    pub(crate) theme: Theme,
    pub(crate) tabs: Vec<Tab>,
    pub(crate) active: usize,
    pub(crate) workspace: Option<String>,
    pub(crate) overview: Option<PaneId>,
    pub(crate) rewind: Option<crate::rewind::View>,
    pub(crate) workspace_dirs: std::collections::BTreeSet<PaneId>,
    pub(crate) workspace_panel: Option<usize>,
    pub(crate) workspace_index: std::cell::RefCell<crate::workspace_panel::Index>,
    pub(crate) workspace_info: crate::session::WorkspaceInfo,
    pub(crate) workspaces: Vec<crate::workspaces::Workspace>,
    pub(crate) panes: HashMap<PaneId, Pane>,
    pub(crate) pane_ids: Arc<std::sync::atomic::AtomicU64>,
    pub(crate) size: (f32, f32),
    pub(crate) scale: f32,
    pub(crate) zoom: f32,
    pub(crate) focused: bool,
    system_dark: bool,
    system_animations: bool,
    pub(crate) effects: Vec<Effect>,
    pub offered_grants: std::rc::Rc<std::cell::RefCell<Vec<crate::extensions::Grant>>>,
    pub(crate) extensions: std::sync::Arc<crate::extensions::Snapshot>,
    pub(crate) catalog_request: Option<String>,
    pub(crate) extension_versions: std::collections::HashMap<String, String>,
    pub(crate) dirty: bool,
    pub(crate) motion: bool,
    pub(crate) mask_pending: bool,
    pub(crate) image_deadline: Option<Instant>,
    pub(crate) layers: crate::layers::Layers,
    pub(crate) busy: crate::busy::Busy,
    last_frame: Option<Instant>,
    pub(crate) resizing: bool,
    pub(crate) events: Arc<std::sync::Mutex<Queue>>,
    pub(crate) wake: Wake,
    pub(crate) home: Option<String>,
    pub(crate) system_ssh: Option<String>,
    pub(crate) folder_queue: Option<crate::folders::Queue>,
    pub(crate) clipboard_queue: Option<crate::folders::ClipboardQueue>,
    pub(crate) folder_actions: std::collections::VecDeque<crate::folder_saves::Action>,
    pub(crate) children_probe: Option<ChildrenBatchProbe>,
    pub(crate) close_probe: Option<crate::close_probe::Probe>,
    pub(crate) close_confirm: Option<crate::close::CloseConfirm>,
    pub(crate) closing: Option<crate::session::WindowState>,
    pub(crate) mouse: (f32, f32),
    pub(crate) drag: Drag,
    last_click: Option<(Instant, f32, f32, u8, MouseButton)>,
    pub(crate) hover: HitArea,
    pub(crate) pointer_layer: crate::pointer::Owner,
    pub(crate) hover_state: crate::hover::HoverState,
    pub(crate) tab_strip: crate::tab_motion::TabStrip,
    pub(crate) hover_link: Option<HoverLink>,
    pub(crate) link_cache: crate::hover::LinkCache,
    pub(crate) overlay: Option<Overlay>,
    pub(crate) quick_selection: Option<crate::quick_selection::QuickSelection>,
    pub(crate) session_search: crate::search_sessions::SessionSearch,
    pub(crate) settings_display: crate::settings::DisplayValues,
    pub(crate) settings: Option<crate::settings::SettingsPage>,
    pub(crate) config_path: Option<String>,
    pub(crate) invalid_quick_pattern: Option<String>,
    pub(crate) config_status: Option<Result<(), String>>,
    pub(crate) launcher_installed: Option<bool>,
    pub(crate) tray_supported: bool,
    pub(crate) default_terminal: crate::default_terminal::State,
    pub(crate) start_menu_shortcut: bool,
    pub(crate) installation: crate::installation::State,
    pub(crate) config_encrypted: bool,
    pub(crate) type_secret_request: Option<(PaneId, u64)>,
    pub(crate) vault_prompt: Option<crate::vault_settings::VaultDialog>,
    pub(crate) config_editor: crate::config_editor::ConfigEditor,
    pub(crate) vault: crate::settings::VaultView,
    pub(crate) sync_view: crate::sync::View,
    pub(crate) vault_input_id: u64,
    pub(crate) ssh_editor_request: u64,
    pub(crate) ssh_auth: BTreeMap<PaneId, crate::ssh_auth::Panel>,
    pub(crate) ssh_host_keys: BTreeMap<PaneId, crate::ssh_host_key::Panel>,
    pub(crate) ssh_status: BTreeMap<PaneId, crate::ssh_status::Tracker>,
    pub(crate) drop_hint: Option<crate::file_drop::Hint>,
    pub(crate) ssh_forwards: BTreeMap<PaneId, Vec<aster_proto::ssh_forward::ForwardStatus>>,
    pub(crate) ssh_forward_form: Option<crate::ssh_forward_form::ForwardForm>,
    pub(crate) ssh_auth_paste: Option<(u64, PaneId, u64, usize)>,
    pub(crate) ssh_algorithm_catalog: aster_proto::ssh::AlgorithmCatalog,
    pub(crate) menu: Option<crate::menu::Menu>,
    pub(crate) rename: Option<crate::tabs::Rename>,
    pub(crate) pane_rename: Option<crate::pane_header::Rename>,
    pub(crate) pane_profile_probe: Option<crate::pane_header::ProfileProbe>,
    pub(crate) snippet_panel: Option<crate::snippet_panel::Panel>,
    pub(crate) group_launches: Vec<crate::profile_group::Batch>,
    pub(crate) profile_sidebar: crate::profile_sidebar::ProfileSidebar,
    pub(crate) panel_motion: crate::panel_motion::Panels,
    pub(crate) control_motion: crate::control_motion::Controls,
    pub(crate) list_motion: crate::list_motion::Lists,
    pub(crate) rearrange: Option<crate::rearrange::Rearrange>,
    pub(crate) paste_editor: Option<crate::paste_editor::PasteEditor>,
    pub(crate) paste_request: u64,
    pub(crate) clipboard_requests: crate::paste_target::Requests,
    pub(crate) paste_confirm: Option<crate::paste::PasteConfirm>,
    pub(crate) clipboard_writes: crate::clipboard_write::ClipboardWrites,
    pub(crate) files: Option<crate::files::FilesPage>,
    pub(crate) file_labels: crate::file_labels::Labels,
    pub(crate) transfers: crate::file_transfers::Transfers,
    pub(crate) transfer_seq: Arc<std::sync::atomic::AtomicU64>,
    pub(crate) last_dirs: HashMap<PaneId, String>,
    pub(crate) offers: HashMap<PaneId, (PaneTransfer, String)>,
    pub(crate) prompts: HashMap<PaneId, crate::sudo::Prompt>,
    can_elevate: bool,
    pub(crate) bell: Option<(PaneId, Instant)>,
    last_bell: Option<Instant>,
    bell_pane: Option<PaneId>,
    translucent: bool,
    backdrop: bool,
    pub(crate) search: Option<crate::search::SearchBar>,
    pub(crate) pane_search: crate::search::PaneSearch,
    pub(crate) key_table: Option<crate::key_tables::ActiveTable>,
    key_details: crate::keyboard_protocol::KeyDetails,
    reported_keys: HashMap<(Key, Option<u32>), PaneId>,
    protocol_chars: usize,
    pub(crate) swallow_char: bool,
    pub(crate) swallow_chord: Option<Key>,
    pub(crate) mouse_mods: Mods,
    modifier_gesture: shortcut_input::ModifierGesture,
    pub(crate) closed_tabs: Vec<crate::session::TabState>,
    pub(crate) saved_files: BTreeMap<PaneId, crate::file_viewer::SavedFile>,
    pub(crate) restored_file_connections: Vec<PaneId>,
    pub(crate) viewer_requests: crate::viewer_requests::Requests,
    pub(crate) viewer_reads: std::collections::BTreeSet<PaneId>,
    pub(crate) hook_previews: std::collections::BTreeMap<PaneId, (PaneId, u64)>,
    pub(crate) crash: crate::crash_notice::Notice,
    pub(crate) manager: crate::session_manager::Manager,
    pub(crate) released_viewer_images: Vec<u64>,
    pub(crate) file_viewers: BTreeMap<PaneId, crate::file_viewer::Viewer>,
    pub(crate) document_cache: crate::accessibility::DocumentCache,
    pub(crate) announcer: crate::accessibility::Announcer,
    pub(crate) running_macro: Option<crate::macro_runner::Running>,
    pub(crate) inspectors: BTreeMap<PaneId, crate::inspector::Inspector>,
    pub(crate) command_bookmarks: BTreeMap<PaneId, crate::output_views::Bookmarks>,
    pub(crate) floating: Option<crate::floating::Floating>,
    pub(crate) match_notifications: HashMap<Arc<str>, Instant>,
    pub(crate) highlight_rules: Vec<crate::highlights::Rule>,
    pub(crate) highlight_generation: u64,
    pub(crate) highlight_jump: Option<crate::highlights::Jump>,
    pub(crate) drawn_panes: HashMap<PaneId, (u64, Instant)>,
    pub(crate) frame_stamp: (u64, Option<Instant>),
    pub(crate) copy_mode: Option<crate::copy_mode::CopyMode>,
    pub(crate) copy_search: crate::copy_mode::CopySearch,
    pub(crate) multiplexers: crate::multiplexer::Groups,
    pub(crate) git_views: BTreeMap<PaneId, crate::git_diff::Viewer>,
    pub(crate) git_status: BTreeMap<PaneId, crate::git_status::PaneGit>,
    last_tab: Option<PaneId>,
    pub(crate) mru: crate::tabs::MruTabs,
    current_tab: Option<PaneId>,
    pub(crate) broadcast: Option<Broadcast>,
    pub(crate) blocked_input_at: Option<Instant>,
    pub(crate) recent: Vec<String>,
    pub(crate) profile_badges: crate::picker::BadgeCache,
    pub(crate) start_selected: usize,
    frame_override: Option<crate::config::WindowFrame>,
    pub(crate) tab_bar_override: Option<bool>,
    fullscreen: bool,
    pub(crate) workspace_offers: std::collections::VecDeque<crate::workspaces::WorkspaceOffer>,
    pub(crate) pending_closes: Vec<crate::undo_close::Pending>,
    pub(crate) undo_pressed: bool,
    pub(crate) tab_toast: Option<crate::notices::Toast>,
    pub(crate) update_notice: Option<crate::update::UpdateNotice>,
    pub(crate) font_faces: Option<(String, Option<Vec<crate::font_faces::FontFace>>)>,
    pub(crate) monospace_fonts: Vec<String>,
    pub(crate) all_fonts: Vec<String>,
    pub(crate) background_launches: Vec<PaneId>,
    pub(crate) profile_collapsed: std::collections::BTreeSet<crate::profiles_page::Header>,
    pub(crate) settings_stash: Option<crate::settings::SettingsPage>,
    pub(crate) shown_progress: Option<Progress>,
    pub(crate) swallow_control: bool,
    blink: crate::cursor_motion::Blink,
    pub(crate) blink_pane: Option<PaneId>,
    timer_due: Option<Instant>,
    pub(crate) metrics: Option<Metrics>,
    pub(crate) frame_cells: crate::pane_frame::Cells,
    pub(crate) layout: Layout,
    pub(crate) pane_motion: crate::pane_motion::PaneMotion,
    pub(crate) rearrange_motion: crate::pane_motion::RearrangeMotion,
    pub(crate) chrome: Chrome,
    pub(crate) primary: crate::primary_selection::Primary,
    pub(crate) preedit: Preedit,
    title: String,
    title_buffer: String,
    cursor_icon: CursorIcon,
    pointer_hidden: bool,
    ime_area: Rect,
    system_language: String,
}

impl App {
    pub fn new(mut config: Config, detected: Vec<Profile>, system_dark: bool, home: Option<String>, wake: Wake) -> App {
        config.normalize_geometry();
        let mut profiles = detected.clone();
        profiles.extend(config.profiles.iter().cloned());
        let keymap = Keymap::with_mru(&config.hotkeys, config.appearance.mru_tabs);
        let invalid_quick_pattern = config.invalid_quick_select_patterns().next().cloned();
        let mut app = App {
            vault: crate::settings::VaultView { configured: !config.vault.sealed.is_empty(), ..Default::default() },
            sync_view: crate::sync::View::default(),
            vault_input_id: 0,
            ssh_editor_request: 0,
            ssh_auth: BTreeMap::new(),
            ssh_host_keys: BTreeMap::new(),
            ssh_status: BTreeMap::new(),
            drop_hint: None,
            ssh_forwards: BTreeMap::new(),
            ssh_forward_form: None,
            ssh_auth_paste: None,
            ssh_algorithm_catalog: Default::default(),
            restart_baseline: crate::settings::RestartSettings::from_config(&config),
            invalid_quick_pattern,
            font_plan: std::sync::Arc::new(config.font_plan()),
            tab_matchers: crate::tab_rules::compile(&config.tab_rules),
            local_hostname: None,
            secret_patterns: config.privacy.patterns(),
            last_mask_mode: match config.privacy.mask_secrets {
                crate::config::MaskSecrets::Off => crate::config::MaskSecrets::ScreenAndCopies,
                mode => mode,
            },
            macro_revision: 0,
            snapshot_revision: 0,
            config,
            profiles,
            detected,
            schemes: {
                static BUILTIN: std::sync::LazyLock<Vec<Scheme>> = std::sync::LazyLock::new(schemes::builtin);
                &BUILTIN
            },
            scheme_preview: None,
            keymap,
            chord_hint: Default::default(),
            setting_tip: Default::default(),
            palette: Palette::default(),
            background: Default::default(),
            profile_palettes: Default::default(),
            extension_color_schemes: Vec::new(),
            theme: Theme::from_palette(&Palette::default()),
            tabs: Vec::new(),
            active: 0,
            workspace: None,
            overview: None,
            rewind: None,
            workspace_dirs: Default::default(),
            workspace_panel: None,
            workspace_index: Default::default(),
            workspace_info: Default::default(),
            workspaces: Vec::new(),
            panes: HashMap::new(),
            pane_ids: Arc::new(std::sync::atomic::AtomicU64::new(1)),
            size: (0.0, 0.0),
            scale: 1.0,
            zoom: 0.0,
            focused: true,
            system_dark,
            system_animations: true,
            effects: Vec::new(),
            extensions: Default::default(),
            catalog_request: None,
            extension_versions: Default::default(),
            offered_grants: Default::default(),
            dirty: true,
            motion: false,
            mask_pending: false,
            image_deadline: None,
            layers: crate::layers::Layers::default(),
            busy: crate::busy::Busy::default(),
            last_frame: None,
            resizing: false,
            events: Default::default(),
            wake,
            home,
            system_ssh: None,
            folder_queue: None,
            clipboard_queue: None,
            folder_actions: Default::default(),
            children_probe: None,
            close_probe: None,
            close_confirm: None,
            closing: None,
            mouse: (-1.0, -1.0),
            drag: Drag::None,
            last_click: None,
            hover: HitArea::Client,
            pointer_layer: Default::default(),
            hover_state: Default::default(),
            tab_strip: Default::default(),
            hover_link: None,
            link_cache: Default::default(),
            overlay: None,
            quick_selection: None,
            session_search: Default::default(),
            settings_display: Default::default(),
            settings: None,
            config_path: None,
            config_status: None,
            launcher_installed: None,
            tray_supported: cfg!(windows),
            default_terminal: Default::default(),
            start_menu_shortcut: false,
            installation: Default::default(),
            config_encrypted: false,
            type_secret_request: None,
            vault_prompt: None,
            config_editor: crate::config_editor::ConfigEditor::default(),
            menu: None,
            rename: None,
            pane_rename: None,
            pane_profile_probe: None,
            snippet_panel: None,
            group_launches: Vec::new(),
            profile_sidebar: Default::default(),
            panel_motion: Default::default(),
            control_motion: Default::default(),
            list_motion: Default::default(),
            rearrange: None,
            paste_confirm: None,
            paste_editor: None,
            paste_request: 0,
            clipboard_requests: Default::default(),
            clipboard_writes: Default::default(),
            files: None,
            file_labels: Default::default(),
            transfers: Default::default(),
            transfer_seq: Arc::new(std::sync::atomic::AtomicU64::new(1)),
            last_dirs: HashMap::new(),
            offers: HashMap::new(),
            prompts: HashMap::new(),
            can_elevate: false,
            bell: None,
            last_bell: None,
            bell_pane: None,
            translucent: false,
            backdrop: false,
            search: None,
            pane_search: Default::default(),
            key_table: None,
            key_details: Default::default(),
            reported_keys: Default::default(),
            protocol_chars: 0,
            swallow_char: false,
            swallow_chord: None,
            mouse_mods: Mods::NONE,
            modifier_gesture: Default::default(),
            closed_tabs: Vec::new(),
            released_viewer_images: Vec::new(),
            file_viewers: BTreeMap::new(),
            manager: Default::default(),
            crash: Default::default(),
            hook_previews: Default::default(),
            saved_files: BTreeMap::new(),
            viewer_reads: Default::default(),
            restored_file_connections: Vec::new(),
            viewer_requests: Default::default(),
            document_cache: Default::default(),
            announcer: Default::default(),
            running_macro: None,
            inspectors: BTreeMap::new(),
            command_bookmarks: BTreeMap::new(),
            floating: None,
            match_notifications: HashMap::new(),
            highlight_rules: Vec::new(),
            highlight_generation: 0,
            highlight_jump: None,
            drawn_panes: HashMap::new(),
            frame_stamp: (0, None),
            copy_mode: None,
            copy_search: Default::default(),
            git_views: Default::default(),
            multiplexers: Default::default(),
            git_status: BTreeMap::new(),
            last_tab: None,
            mru: crate::tabs::MruTabs::default(),
            current_tab: None,
            broadcast: None,
            blocked_input_at: None,
            recent: Vec::new(),
            profile_badges: Default::default(),
            start_selected: 0,
            frame_override: None,
            tab_bar_override: None,
            fullscreen: false,
            workspace_offers: Default::default(),
            local_hms: |_| None,
            pending_closes: Vec::new(),
            undo_pressed: false,
            tab_toast: None,
            update_notice: None,
            font_faces: None,
            monospace_fonts: Vec::new(),
            all_fonts: Vec::new(),
            settings_stash: None,
            background_launches: Vec::new(),
            profile_collapsed: Default::default(),
            shown_progress: None,
            swallow_control: false,
            blink: crate::cursor_motion::Blink::new(Instant::now()),
            blink_pane: None,
            timer_due: None,
            metrics: None,
            frame_cells: Default::default(),
            layout: Layout::default(),
            pane_motion: Default::default(),
            rearrange_motion: Default::default(),
            chrome: Chrome::default(),
            primary: Default::default(),
            preedit: Preedit::default(),
            title: String::new(),
            title_buffer: String::new(),
            cursor_icon: CursorIcon::Default,
            pointer_hidden: false,
            ime_area: Rect::default(),
            system_language: "en".to_owned(),
        };
        app.restyle();
        app.apply_language();
        app.compile_highlights();
        app.sync_profile_sidebar();
        app.effects.push(Effect::WindowFrame(app.window_frame()));
        app.effects.push(Effect::Surface { backdrop: app.config.appearance.backdrop, blur: effective_background_blur(&app.config.appearance) });
        app.request_background_image();
        app
    }

    pub fn set_surface(&mut self, translucent: bool, backdrop: bool) {
        if (self.translucent, self.backdrop) != (translucent, backdrop) {
            self.translucent = translucent;
            self.backdrop = backdrop;
            self.restyle();
        }
    }

    pub fn transfer_offered(&mut self, pane: PaneId, state: PaneTransfer) {
        if state == PaneTransfer::None {
            self.offers.remove(&pane);
        } else if self.transfer(pane) != state {
            self.offers.insert(pane, (state, String::new()));
        }
        self.dirty = true;
    }

    pub fn transfer(&self, pane: PaneId) -> PaneTransfer {
        self.offers.get(&pane).map_or(PaneTransfer::None, |o| o.0)
    }

    pub fn offer(&self, pane: PaneId) -> Option<&str> {
        self.offers.get(&pane).filter(|o| o.0 == PaneTransfer::AwaitingFiles).map(|o| o.1.as_str())
    }

    pub(crate) fn offered_pane(&self) -> Option<PaneId> {
        self.focused_pane().filter(|p| self.offers.contains_key(p))
    }

    fn awaiting_pane(&self) -> Option<PaneId> {
        self.offered_pane().filter(|p| self.transfer(*p) == PaneTransfer::AwaitingFiles)
    }

    fn offer_key(&mut self, pane: PaneId, key: Key, mods: Mods) {
        let interrupt = key == Key::Escape || (matches!(key, Key::Char('C' | 'c')) && mods.ctrl && !mods.shift && !mods.alt);
        match self.transfer(pane) {
            PaneTransfer::Incoming => {
                if interrupt {
                    self.offers.remove(&pane);
                    self.effects.push(Effect::CancelTransfer { pane });
                    self.dirty = true;
                } else if key == Key::Enter {
                    self.offers.insert(pane, (PaneTransfer::Running, String::new()));
                    self.effects.push(Effect::AcceptTransfer { pane });
                    self.dirty = true;
                }
                return;
            }
            PaneTransfer::Running => {
                if interrupt {
                    self.offers.remove(&pane);
                    self.effects.push(Effect::CancelTransfer { pane });
                    self.dirty = true;
                }
                return;
            }
            PaneTransfer::AwaitingFiles | PaneTransfer::DebugPath { .. } | PaneTransfer::None => {}
        }
        self.dirty = true;
        match key {
            Key::Escape => {
                if !matches!(self.transfer(pane), PaneTransfer::DebugPath { .. }) { self.effects.push(Effect::CancelTransfer { pane }); }
                self.offers.remove(&pane);
            }
            Key::Enter => {
                let path = self.offers.get(&pane).map(|p| p.1.trim().trim_matches('"').to_owned()).unwrap_or_default();
                if !path.is_empty() {
                    if let PaneTransfer::DebugPath { fixture } = self.transfer(pane) {
                        self.offers.remove(&pane);
                        return self.load_debug_output(crate::debug_output::Source::File { path: path.into(), fixture });
                    }
                    if self.input_blocked(pane) { return; }
                    self.effects.push(Effect::SendFiles { pane, files: vec![std::path::PathBuf::from(path)] });
                    if let Some(p) = self.offers.get_mut(&pane) {
                        p.1.clear();
                    }
                }
            }
            Key::Backspace => {
                if let Some((_, p)) = self.offers.get_mut(&pane) {
                    if mods.ctrl {
                        p.clear();
                    } else {
                        p.pop();
                    }
                }
            }
            Key::Char('V') if mods.ctrl => self.request_paste(),
            _ => {}
        }
    }

    pub fn set_children_batch_probe(&mut self, probe: ChildrenBatchProbe) {
        self.children_probe = Some(probe);
    }

    pub(crate) fn close_tab_asking(&mut self, index: usize) {
        if let Some(rep) = self.tabs.get(index).map(|t| t.focus) {
            self.request_close(crate::close::CloseTarget::Tabs(vec![rep]));
        }
    }

    pub fn set_pane_pid(&mut self, pane: PaneId, pid: u32) {
        self.group_result(pane, true);
        let now = self.clock();
        if let Some(p) = self.panes.get_mut(&pane) {
            p.folder.reset();
            self.git_status.remove(&pane);
            p.pid = Some(pid);
            let connected = std::mem::take(&mut p.ssh_connecting);
            self.dirty |= connected;
            if connected {
                self.ssh_status.entry(pane).or_default().connected(now);
            }
            if !self.tab_matchers.is_empty() { self.refresh_pane_rule(pane, true); }
        }
    }

    pub(crate) fn pane_connecting(&self, id: PaneId) -> bool {
        self.panes.get(&id).is_some_and(|pane| pane.ssh_connecting || (pane.profile.ssh.is_some() && pane.reconnect_at.is_some()))
    }

    pub(crate) fn pane_cwd(&self, id: PaneId) -> Option<String> {
        self.panes.get(&id)?.known_folder()
    }

    pub fn set_system_language(&mut self, code: &str) {
        self.system_language = code.to_owned();
        self.apply_language();
    }

    pub fn system_language(&self) -> &str {
        &self.system_language
    }

    fn apply_language(&mut self) {
        let code = crate::i18n::resolve(&self.config.appearance.language, &self.system_language);
        crate::i18n::set_language(code);
        self.dirty = true;
    }

    pub fn set_ssh(&mut self, command: Option<String>) {
        self.system_ssh = command;
        self.refresh_quick_ssh();
    }

    pub fn set_ssh_algorithm_catalog(&mut self, catalog: aster_proto::ssh::AlgorithmCatalog) {
        self.ssh_algorithm_catalog = catalog;
    }

    pub fn profiles(&self) -> &[Profile] {
        &self.profiles
    }

    pub fn is_dark(&self) -> bool {
        self.theme.dark
    }

    fn restyle(&mut self) {
        let dark = self.scheme_is_dark();
        let fallback = if dark { Palette::DARK } else { Palette::LIGHT };
        self.profile_palettes.get_mut().clear();
        let mut palette = self.extended_palette(self.scheme(self.current_scheme()).unwrap_or(fallback));
        palette.bold_is_bright = self.config.terminal.draw_bold_text_in_bright_colors;
        self.palette = palette;
        for (&id, pane) in &self.panes { pane.terminal.lock().set_palette(self.pane_palette(id)); }
        let mut theme = if self.config.appearance.ui_from_scheme { Theme::from_palette(&palette) } else { Theme::fixed(&palette, dark) };
        let opacity = if self.translucent { self.config.appearance.opacity.clamp(0.2, 1.0) } else { 1.0 };
        let alpha = (opacity * 255.0).round() as u8;
        theme.background = theme.background.alpha(alpha);
        theme.chrome = theme.chrome.alpha(if self.backdrop { 0 } else { alpha });
        self.theme = theme;
        self.dirty = true;
    }

    fn custom_schemes(&self) -> Vec<Scheme> {
        self.config
            .color_schemes
            .iter()
            .filter_map(|c| {
                let palette = c.palette()?;
                Some(Scheme { name: c.name.clone(), palette })
            })
            .collect()
    }

    pub(crate) fn available_schemes(&self) -> impl Iterator<Item = (Scheme, bool, Option<&str>)> + '_ {
        self.custom_schemes().into_iter().map(|s| (s, true, None))
            .chain(self.schemes.iter().cloned().map(|s| (s, false, None)))
            .chain(self.extension_color_schemes.iter().map(|(s, source)| (s.clone(), false, Some(source.as_str()))))
    }

    pub fn scheme_names(&self) -> Vec<String> {
        self.config.color_schemes.iter().filter(|s| s.palette().is_some()).map(|s| s.name.clone())
            .chain(self.schemes.iter().map(|s| s.name.clone()))
            .chain(self.extension_color_schemes.iter().map(|(s, _)| s.name.clone())).collect()
    }

    pub(crate) fn scheme(&self, name: &str) -> Option<Palette> {
        self.config.color_schemes.iter().filter(|s| s.name.eq_ignore_ascii_case(name)).find_map(|s| s.palette())
            .or_else(|| self.schemes.iter().find(|s| s.name.eq_ignore_ascii_case(name)).map(|s| s.palette))
            .or_else(|| self.extension_color_schemes.iter().find(|(s, _)| s.name.eq_ignore_ascii_case(name)).map(|(s, _)| s.palette))
    }

    fn refresh_extension_schemes(&mut self) {
        self.extension_color_schemes = self.extension_schemes(self.config.color_schemes.iter().map(|s| s.name.clone())
            .chain(self.schemes.iter().map(|s| s.name.clone())));
        self.sync_scheme_rows();
    }

    pub fn set_detected_profiles(&mut self, profiles: Vec<Profile>) {
        if self.detected != profiles {
            self.detected = profiles;
            self.refresh_extension_contributions();
            self.dirty = true;
        }
    }

    pub fn notify_safe_mode(&mut self) {
        self.tab_toast = Some(crate::notices::Toast::new(crate::i18n::t("Safe mode: extensions are turned off for this session").to_owned(), self.clock(), Duration::from_secs(12), false));
        self.dirty = true;
    }

    pub(crate) fn refresh_extension_contributions(&mut self) {
        self.profile_badges.get_mut().clear();
        self.profiles.clone_from(&self.detected);
        self.profiles.extend(self.config.profiles.iter().cloned());
        self.profiles.extend(self.extension_profiles());
        self.reset_shortcut();
        self.keymap = self.extension_keymap();
        self.sync_profile_page();
        self.sync_profile_sidebar();
        self.refresh_profile_choices();
        self.refresh_extension_schemes();
        self.restyle();
    }

    pub(crate) fn extended_palette(&self, palette: Palette) -> Palette {
        let palette = palette.with_faint_opacity(self.config.font.faint_opacity);
        if self.config.colors.generate_256 { palette.with_extended_colors(self.config.colors.harmonious) } else { palette }
    }

    fn tab_style_value<'a>(&self, profile: Option<&'a str>, rule: Option<&'a str>) -> Option<&'a str> {
        let profile = profile.filter(|s| !s.is_empty());
        if self.config.tab_rules_override_profile { rule.or(profile) } else { profile.or(rule) }
    }

    pub(crate) fn pane_palette(&self, id: PaneId) -> Palette {
        let Some(pane) = self.panes.get(&id) else { return self.palette };
        let rule = pane.tab_rule.index.and_then(|i| self.config.tab_rules.get(i)).and_then(|r| r.scheme.as_deref());
        let Some(name) = self.tab_style_value(pane.profile.scheme.as_deref(), rule) else { return self.palette };
        let cached = self.profile_palettes.borrow().get(name).copied();
        let mut palette = match cached {
            Some(palette) => palette,
            None => {
                let Some(palette) = self.scheme(name) else { return self.palette };
                let palette = self.extended_palette(palette);
                self.profile_palettes.borrow_mut().insert(name.to_owned(), palette);
                palette
            }
        };
        palette.bold_is_bright = self.palette.bold_is_bright;
        palette
    }

    fn scheme_is_dark(&self) -> bool {
        match self.config.appearance.color_scheme_mode {
            SchemeMode::Dark => true,
            SchemeMode::Light => false,
            SchemeMode::Auto => self.system_dark,
        }
    }

    pub(crate) fn active_scheme_tab(&self) -> crate::settings_colors::SchemeTab {
        if self.scheme_is_dark() {
            crate::settings_colors::SchemeTab::Dark
        } else {
            crate::settings_colors::SchemeTab::Light
        }
    }

    pub(crate) fn current_scheme(&self) -> &str {
        let tab = self.active_scheme_tab();
        if let Some((target, name)) = &self.scheme_preview {
            if *target == tab && self.overlay.as_ref().is_some_and(|o| o.kind == OverlayKind::Schemes) { return name; }
        }
        tab.name(&self.config.appearance)
    }

    pub(crate) fn cancel_scheme_preview(&mut self) {
        if self.scheme_preview.take().is_some() { self.restyle(); }
    }

    pub(crate) fn clear_stale_preview(&mut self) {
        if self.scheme_preview.is_some() && self.overlay.as_ref().is_none_or(|o| o.kind != OverlayKind::Schemes) {
            self.cancel_scheme_preview();
        }
    }

    fn apply_scheme(&mut self, name: String) {
        if self.scheme(&name).is_none() { return self.cancel_scheme_preview(); }
        if self.config.read_only() { return self.warn_read_only_config(); }
        let tab = self.scheme_preview.as_ref().map_or_else(|| self.active_scheme_tab(), |(tab, _)| *tab);
        let mut config = self.config.clone();
        *tab.name_mut(&mut config.appearance) = name;
        self.set_config(config);
        self.push_save_config();
    }
    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn animations(&self) -> bool {
        self.config.appearance.animations.enabled(self.system_animations)
    }

    pub fn clock(&self) -> Instant {
        let now = Instant::now();
        self.last_frame.map_or(now, |last| now.max(last))
    }

    pub fn set_system_animations(&mut self, on: bool) {
        let before = self.animations();
        self.system_animations = on;
        let after = self.animations();
        if after == before {
            return;
        }
        if after {
            self.reset_blink();
        } else {
            self.reset_animations();
        }
        self.apply_terminal_options();
    }

    pub fn set_config(&mut self, mut config: Config) {
        if self.config.appearance.ui_font != config.appearance.ui_font {
            if let Some(notice) = &mut self.update_notice { notice.wrap_key = None; }
        }
        let had_preview = self.scheme_preview.take().is_some();
        if self.overlay.as_ref().is_some_and(|o| o.kind == OverlayKind::Schemes) { self.overlay = None; }
        config.normalize_geometry();
        let archive_changed = self.config.terminal.archive_history_mb != config.terminal.archive_history_mb;
        let options_changed = crate::config_changes::terminal_options(&self.config, &config);
        let style_changed = had_preview || crate::config_changes::style(&self.config, &config);
        if !config.mouse.hide_while_typing { self.hide_pointer(false); }
        let background_changed = self.config.appearance.background_image != config.appearance.background_image;
        let schemes_changed = self.config.color_schemes != config.color_schemes;
        let selection_changed = self.config.appearance.color_scheme != config.appearance.color_scheme
            || self.config.appearance.light_color_scheme != config.appearance.light_color_scheme;
        let highlights_changed = self.config.highlights != config.highlights;
        let changed_version = config.version != self.config.version;
        let extensions_changed = self.config.extensions.disabled != config.extensions.disabled;
        let extension_index_changed = self.config.extensions.index_url != config.extensions.index_url;
        let profiles_changed = extensions_changed || self.config.groups != config.groups || self.config.profiles != config.profiles || self.config.hidden_profiles != config.hidden_profiles || self.config.profile_defaults != config.profile_defaults || self.config.terminal.profile != config.terminal.profile;
        let visibility_changed = self.config.builtin_profiles != config.builtin_profiles;
        let keymap_changed = extensions_changed || self.config.hotkeys != config.hotkeys || self.config.appearance.mru_tabs != config.appearance.mru_tabs;
        let sidebar_changed = profiles_changed || visibility_changed || self.config.appearance.profile_sidebar != config.appearance.profile_sidebar;
        let blink_changed = self.config.appearance.animations != config.appearance.animations
            || self.config.terminal.cursor_blink != config.terminal.cursor_blink
            || self.config.terminal.cursor_blink_style != config.terminal.cursor_blink_style;
        let activity_changed = self.config.notifications.activity != config.notifications.activity
            || self.config.notifications.activity_silence_seconds != config.notifications.activity_silence_seconds;
        self.mru.cancel();
        let blur = effective_background_blur(&config.appearance);
        if config.appearance.backdrop != self.config.appearance.backdrop || blur != effective_background_blur(&self.config.appearance) {
            self.effects.push(Effect::Surface { backdrop: config.appearance.backdrop, blur });
        }
        let sync_changed = !self.config.sync.same_store(&config.sync) || self.config.sync.ready() != config.sync.ready();
        if profiles_changed || config.quick_select != self.config.quick_select {
            self.invalid_quick_pattern = config.invalid_quick_select_patterns().next().cloned();
        }
        let font_plan = config.font_plan();
        if *self.font_plan != font_plan { self.font_plan = std::sync::Arc::new(font_plan); }
        let tables_changed = !self.config.key_tables.keys().eq(config.key_tables.keys());
        if self.config.key_tables != config.key_tables { self.key_table = None; }
        if self.config.terminal.command_history != config.terminal.command_history {
            for p in self.panes.values() { p.terminal.lock().record_completed_commands(config.terminal.command_history && !p.profile.private && !p.profile.viewer); }
        }
        if self.config.appearance.window_frame != config.appearance.window_frame {
            self.frame_override = None;
            self.effects.push(Effect::WindowFrame(config.appearance.window_frame));
        }
        if self.config.privacy != config.privacy {
            if self.overlay.as_ref().is_some_and(|o| o.kind.searches_output()) { self.close_overlay(); }
            self.secret_patterns = config.privacy.patterns();
            if self.secret_patterns.is_some() && (self.config.privacy.mask_secrets == crate::config::MaskSecrets::Off
                || self.config.privacy.secret_patterns != config.privacy.secret_patterns) {
                self.discard_closed_output();
            }
            self.effects.push(Effect::LogMask(self.secret_patterns.clone()));
            if config.privacy.mask_secrets != crate::config::MaskSecrets::Off { self.last_mask_mode = config.privacy.mask_secrets; }
            for pane in self.panes.values_mut() {
                pane.screen_mask = Default::default();
                pane.decoration_text = Default::default();
            }
        }
        let tab_rules_changed = self.config.tab_rules != config.tab_rules || self.config.terminal.header_user_vars != config.terminal.header_user_vars;
        self.settings_display.clear();
        if self.overlay.as_ref().is_some_and(|o| matches!(o.kind, OverlayKind::EnvSets(_))) && self.config.env_sets != config.env_sets {
            self.overlay = None;
            self.output_notice(crate::i18n::t("Environment sets changed. Select again."));
        }
        if self.config.macros != config.macros { self.macro_revision = self.macro_revision.wrapping_add(1); }
        if self.config.snapshots != config.snapshots { self.snapshot_revision = self.snapshot_revision.wrapping_add(1); }
        let snippets_changed = self.snippet_panel.is_some() && self.config.snippets != config.snippets;
        let client_changed = self.system_ssh.is_none() && self.config.ssh.client != config.ssh.client;
        self.config = config;
        if client_changed { self.refresh_quick_ssh(); }
        if tab_rules_changed {
            self.tab_matchers = crate::tab_rules::compile(&self.config.tab_rules);
            self.refresh_tab_rules(true);
        }
        if highlights_changed || profiles_changed {
            self.compile_highlights();
        }
        if extension_index_changed { self.extension_index_changed(); }
        if profiles_changed {
            self.profile_badges.get_mut().clear();
            self.profiles.clone_from(&self.detected);
            self.profiles.extend(self.config.profiles.iter().cloned());
            self.profiles.extend(self.extension_profiles());
        }
        self.reset_shortcut();
        if keymap_changed {
            self.keymap = self.extension_keymap();
            for page in self.settings.iter_mut().chain(self.settings_stash.iter_mut()) {
                page.invalidate_measurements();
            }
        }
        if sync_changed { self.sync_settings_changed(); }
        if background_changed { self.request_background_image(); }
        self.update_restart_pending();
        if profiles_changed || visibility_changed {
            self.sync_profile_page();
            self.refresh_profile_choices();
        } else if tables_changed {
            self.sync_dynamic_shortcuts();
            self.refresh_dynamic_commands();
        }
        if sidebar_changed { self.sync_profile_sidebar(); }
        if snippets_changed { self.refresh_snippets(true); }
        self.update_announcer(self.clock());
        if activity_changed { self.reset_activity_tracking(); }
        if schemes_changed || extensions_changed { self.refresh_extension_schemes(); }
        else if selection_changed {
            for page in self.settings.iter_mut().chain(self.settings_stash.iter_mut()).filter(|p| p.colors_page()) {
                page.resolve_scheme(&self.config.appearance);
                if !page.query.is_empty() { page.refilter(); }
                page.select_effective_scheme();
            }
        }
        if !self.animations() {
            self.reset_animations();
        } else if blink_changed {
            self.reset_blink();
        }
        self.apply_language();
        if changed_version { self.warn_read_only_config(); }
        if options_changed { self.apply_terminal_options(); }
        if archive_changed && self.search.is_some() { self.rerun_search(); }
        if style_changed || schemes_changed || extensions_changed || profiles_changed || tab_rules_changed { self.restyle(); }
        self.dirty = true;
    }

    fn apply_terminal_options(&self) {
        let options = self.options();
        for (&pane_id,p) in &self.panes {
            let mut vt = p.terminal.lock();
            vt.multiplexer_integration = self.config.terminal.multiplexer_integration && !self.multiplexers.routes.contains_key(&pane_id);
            vt.force_graphemes(self.config.terminal.grapheme_clusters == crate::config::GraphemeClusters::Always);
            vt.set_detect_progress(self.config.terminal.detect_progress);
            vt.configure_images(self.config.terminal.images,self.config.terminal.images_memory_mb);
            vt.image_file_transfer = self.config.terminal.image_file_transfer;
            vt.archive_limit(self.config.terminal.archive_history_mb);
            if *vt.options() != options { vt.set_options(options.clone()); }
        }
    }

    pub fn set_viewport(&mut self, width: u32, height: u32, scale: f32) {
        self.size = (width as f32, height as f32);
        self.scale = scale.max(0.5);
        self.dirty = true;
    }

    pub(crate) fn ui(&self) -> f32 {
        let density = self.config.appearance.density;
        self.scale * if density.is_nan() { 1.0 } else { density.clamp(0.6, 1.4) }
    }

    pub(crate) fn system_shell(&self) -> Option<&Profile> {
        let ids: &[&str] = if cfg!(windows) { &["local:pwsh", "local:powershell", "local:cmd"] } else { &["local:default"] };
        ids.iter().find_map(|id| self.detected.iter().find(|p| p.id == *id))
    }

    pub(crate) fn default_profile_ref(&self) -> Option<&Profile> {
        crate::picker::explicit_default(&self.profiles, &self.config.terminal.profile).or_else(|| self.profiles.first())
    }

    pub fn default_profile(&self) -> Option<Profile> {
        self.default_profile_ref().cloned()
    }

    pub fn open_default_tab(&mut self) {
        if let Some(source) = self.focused_pane().and_then(|p| self.mux_source(p)) { self.effects.push(Effect::Write {pane:source,origin:None,bytes:b"new-window\n".to_vec()}); return; }
        let local_default = self.workspace_info.default_profile.as_ref().and_then(|id| self.profiles.iter().find(|p| &p.id == id)).cloned();
        if let Some(p) = local_default.or_else(|| self.default_profile()) {
            self.open_tab(p);
        }
    }

    pub fn open_fixture_recording_tab(&mut self) {
        let before = self.tabs.len();
        self.open_default_tab();
        if self.tabs.len() > before {
            for pane in self.tabs[self.active].root.panes() {
                if let Some(terminal) = self.terminal(pane) {
                    terminal.lock().enable_fixture_recording();
                }
            }
        }
    }

    pub(crate) fn options(&self) -> Options {
        let cursor = match self.config.terminal.cursor {
            CursorStyle::Block => CursorShape::Block,
            CursorStyle::Beam => CursorShape::Beam,
            CursorStyle::Underline => CursorShape::Underline,
        };
        Options { scrollback: self.config.terminal.scrollback_lines, cursor, blink: self.cursor_blink_enabled(), word_separators: self.config.terminal.word_separator.clone() }
    }

    pub(crate) fn new_pane_in(&mut self, source_profile: Profile, inherited: Option<String>) -> PaneId {
        let profile = crate::profile::effective(&source_profile, &self.config);
        let native_ssh = profile.ssh.is_some() && (self.config.ssh.client == crate::config::SshClient::Native || profile.ssh_options.as_ref().and_then(|o| o.files_only) == Some(true));
        let inherited = inherited.filter(|_| !native_ssh || profile.ssh_options.as_ref().and_then(|o| o.remember_cwd) == Some(true));
        let id = self.pane_ids.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let size = Size::new(80, 24);
        let route = Arc::new(std::sync::RwLock::new((Arc::downgrade(&self.events), self.wake.clone())));
        let sink = Self::terminal_sink(route.clone(), id, 0);
        let terminal = Arc::new(FairMutex::new(Terminal::new(size, self.options(), sink)));
        terminal.lock().multiplexer_integration = self.config.terminal.multiplexer_integration;
        terminal.lock().force_graphemes(self.config.terminal.grapheme_clusters == crate::config::GraphemeClusters::Always);
        terminal.lock().set_detect_progress(self.config.terminal.detect_progress);
        terminal.lock().configure_images(self.config.terminal.images,self.config.terminal.images_memory_mb);
        terminal.lock().image_file_transfer = self.config.terminal.image_file_transfer;
        terminal.lock().archive_limit(self.config.terminal.archive_history_mb);
        let mut env = self.config.terminal.environment.clone();
        env.extend(profile.env.clone());
        for (k, v) in [("TERM", "xterm-256color"), ("COLORTERM", "truecolor")] {
            env.entry(k.to_owned()).or_insert_with(|| v.to_owned());
        }
        if self.config.terminal.identification == crate::config::Identification::Aster {
            env.entry("TERM_PROGRAM".to_owned()).or_insert_with(|| "Aster".to_owned());
            env.entry("TERM_PROGRAM_VERSION".to_owned()).or_insert_with(|| env!("CARGO_PKG_VERSION").to_owned());
        }
        if inherited.is_some() {
            terminal.lock().set_cwd(inherited.clone());
        }
        let (args, cwd) = if native_ssh {
            (profile.args.clone(), inherited.or_else(|| profile.cwd.clone()))
        } else if let Some(args) = crate::ssh::system_shell_in_profile_folder(&profile) {
            (args, self.home.clone())
        } else {
            inherit_cwd(&profile, inherited, self.home.clone())
        };
        let local_environment = profile.is_local().then(|| Box::new(crate::environment::LocalEnvironment {
            global: self.config.terminal.environment.clone(), profile: profile.env.clone(), refresh: self.config.terminal.refresh_environment, set_comspec: self.config.terminal.set_comspec,
            disable_shell_integration: !profile.shell_integration.unwrap_or(self.config.terminal.shell_integration),
        }));
        let launch = Launch { delegation: None, local_environment, elevated: profile.elevated, ssh: profile.ssh.clone(), ssh_options: profile.ssh_options.clone().map(Box::new), serial: profile.serial.clone(), socket: profile.socket.clone(), stream: profile.stream.clone(), clear_after_connect: profile.clear_after_connect, command: profile.command.clone(), args, cwd, env, private: profile.private, cols: 80, rows: 24 };
        let (highlight_rules, errors) = crate::highlights::compile(&profile.highlights);
        terminal.lock().record_completed_commands(self.config.terminal.command_history && !profile.private && !profile.viewer);
        crate::highlights::watch(&terminal, &self.highlight_rules, &highlight_rules, &profile.id);
        if let Some(error) = errors.first() { self.highlight_notice(error); }
        self.panes.insert(id, Pane { group_report: None, terminal, read_only: false, sftp_transfers: None, files_only: false, logging: false, log_override: None, log_serial: 0, on_ssh_connect: None, tab_rule: Default::default(), screen_mask: Default::default(), layout_commands: Vec::new(), layout_due: None, correction: None, decoration_text: Default::default(), notes: Default::default(), fixed_grid: false, row_cache: Default::default(), highlight_cache: Default::default(), route, highlight_rules, source_profile, profile, title: None, name: None, exited: None, pending: Some(launch), retry_launch: None, task_launch: None, task_paused: false, folder: Default::default(), disconnected: false, ssh_connecting: false, ssh_retry: Default::default(), reconnect_at: None, generation: 0, queued: Vec::new(), queued_inputs: Vec::new(), paste_progress: Default::default(), pid: None, host_id: None, restore_buffer: None, size, scroll_acc: 0.0, resize_until: None, seen: 0, activity_seq: 0, status: Default::default(), command_started: None, command_seq: 0 });
        self.panes[&id].terminal.lock().set_palette(self.pane_palette(id));
        self.refresh_pane_rule(id, true);
        id
    }

    pub fn share_window_ids(&mut self, panes: Arc<std::sync::atomic::AtomicU64>, transfers: Arc<std::sync::atomic::AtomicU64>) {
        self.pane_ids = panes;
        self.transfer_seq = transfers;
    }

    pub fn open_tab(&mut self, profile: Profile) {
        let effective = crate::profile::effective(&profile, &self.config);
        let (cwd, lookup) = if effective.cwd.is_some() { (None, None) } else { self.inherited_folder(&effective) };
        self.insert_tab_in_folder(profile, cwd, lookup);
    }

    pub(crate) fn focused_pane(&self) -> Option<PaneId> {
        self.visible_floating().or_else(|| self.tabs.get(self.active).map(|t| t.focus))
    }

    pub(crate) fn serial_pane(&self) -> Option<PaneId> {
        self.focused_pane().filter(|id| self.panes.get(id).is_some_and(|p| p.profile.serial.is_some() && p.pending.is_none() && p.exited.is_none()))
    }

    pub fn pane_exit_policy(&self, pane: PaneId) -> Option<OnExit> {
        self.panes.get(&pane).map(|p| p.profile.on_exit)
    }

    pub(crate) fn prompt_pending_serial(&mut self) {
        let focus = self.focused_pane();
        let settings = focus == Some(SETTINGS_PANE);
        if let Some(OverlayKind::SerialSpeed(pane) | OverlayKind::SerialPort(pane)) = self.overlay.as_ref().map(|o| o.kind) {
            if (focus != Some(pane) && !(settings && self.background_launches.contains(&pane))) || self.panes.get(&pane).is_none_or(|p| p.exited.is_some()) {
                self.overlay = None;
            }
        }
        if self.overlay.is_some() || self.close_confirm.is_some() {
            return;
        }
        let pending = focus.into_iter().chain(self.background_launches.iter().copied().filter(|_| settings)).find_map(|id| {
            let launch = self.panes.get(&id)?.pending.as_ref()?;
            if launch.needs_port() { return Some(OverlayKind::SerialPort(id)); }
            launch.baud_placeholder().map(|_| OverlayKind::SerialSpeed(id))
        });
        if let Some(kind) = pending { self.open_overlay(kind); }
    }

    pub fn serial_ports_ready(&mut self, pane: PaneId, ports: Vec<(String, String)>) {
        let kind = OverlayKind::SerialPort(pane);
        if self.overlay.as_ref().is_none_or(|o| o.kind != kind) { return; }
        if let [(port, _)] = ports.as_slice() {
            self.overlay = None;
            self.choose_serial_port(pane, port);
        } else {
            let mut items: Vec<_> = ports.into_iter().map(|(value, hint)| Pick { label: value.clone(), value, hint, ..Pick::default() }).collect();
            if items.is_empty() {
                items.push(Pick { label: crate::i18n::t("No serial ports found. Scan again").into(), ..Pick::default() });
            }
            self.overlay = Some(Overlay::new(kind, items).opened(self.clock()));
        }
        self.dirty = true;
    }

    fn choose_serial_port(&mut self, pane: PaneId, port: &str) {
        let Some(launch) = self.panes.get_mut(&pane).and_then(|p| p.pending.as_mut()).filter(|l| l.needs_port()) else { return };
        if let Some(spec) = launch.serial.as_mut() {
            *spec = format!("{port}{}", spec.trim_start());
        }
    }

    pub fn focused_terminal(&self) -> Option<Shared> {
        self.focused_pane().and_then(|p| self.terminal(p)).cloned()
    }

    pub fn terminal(&self, pane: PaneId) -> Option<&Shared> {
        self.panes.get(&pane).map(|p| &p.terminal)
    }

    fn split(&mut self, side: Side) {
        let Some(focus) = self.focused_pane().filter(|p| *p != SETTINGS_PANE) else { return };
        let profile = self.panes.get(&focus).filter(|p| !p.profile.viewer).map(|p| p.source_profile.clone()).or_else(|| self.default_profile());
        if let Some(profile) = profile {
            self.split_with(side, profile);
        }
    }

    pub(crate) fn split_with(&mut self, side: Side, mut profile: Profile) {
        if self.focused_pane().is_some_and(|p| self.multiplexers.routes.contains_key(&p)) { return; }
        let Some(focus) = self.focused_pane().filter(|p| *p != SETTINGS_PANE) else { return self.open_tab(profile) };
        if self.tabs.get(self.active).is_none_or(|tab| !tab.root.contains(focus)) { return; }
        let effective = crate::profile::effective(&profile, &self.config);
        profile.private |= self.panes.get(&focus).is_some_and(|p| p.profile.private && !p.profile.viewer);
        let same_profile = self.panes.get(&focus).is_some_and(|p| p.profile.id == profile.id);
        let (cwd, lookup) = if same_profile || effective.cwd.is_none() { self.inherited_folder(&effective) } else { (None, None) };
        let Some((root, id)) = self.profile_tree(profile, cwd, Some(side)) else { return };
        if let Some(p) = self.panes.get_mut(&id) { p.folder.inherited = lookup; }
        self.background_launches.extend(root.panes());
        let tab = &mut self.tabs[self.active];
        tab.zoomed = None;
        tab.root.split_tree(focus, side, root);
        tab.focus = id;
        self.prompt_pending_serial();
        self.dirty = true;
    }

    pub fn close_pane(&mut self, pane: PaneId) {
        if let Some(&(source,remote)) = self.multiplexers.routes.get(&pane) { self.effects.push(Effect::Write { pane:source, origin:None, bytes:format!("kill-pane -t %{remote}\n").into_bytes() }); return; }
        if self.close_floating_pane(pane) {
            return;
        }
        self.mux_event(pane, aster_vt::multiplexer::Event::Exit);
        let Some(ti) = self.tabs.iter().position(|t| t.root.contains(pane)) else {
            return self.close_hidden_pane(pane);
        };
        self.release_pane(pane);
        let tab = &mut self.tabs[ti];
        if tab.root == Node::Leaf(pane) {
            self.remove_tab(ti);
        } else {
            tab.remove_leaf(pane);
        }
        self.dirty = true;
    }

    pub(crate) fn release_pane(&mut self, pane: PaneId) {
        self.mux_event(pane,aster_vt::multiplexer::Event::Exit);
        self.forget_pane_refs(pane);
        macro_rules! remove_entries {
            ($($field:ident)*) => { $(self.$field.remove(&pane);)* };
        }
        crate::window_panes::pane_maps!(remove_entries);
        self.prompts.remove(&pane);
        self.viewer_reads.remove(&pane);
        self.take_managed_resume(pane);
        if self.panes.contains_key(&pane) { self.group_result(pane, true); }
        self.abandon_file_reads(pane);
        self.hook_previews.retain(|_, (source, _)| *source != pane);
        self.forget_clipboard_writes(pane);
        self.end_file_transfers(pane);
        if let Some(p) = self.panes.remove(&pane) {
            if p.exited.is_none() && !p.task_paused {
                self.effects.push(Effect::Kill { pane, host_id: p.host_id });
            }
        }
    }

    pub(crate) fn forget_pane_refs(&mut self, pane: PaneId) {
        self.remove_paste_target(pane);
        self.clear_command_watch(pane);
        self.forget_output_watch_pane(pane);
        self.release_inspector(pane);
        if self.copy_mode.is_some_and(|mode| mode.pane == pane) {
            self.stop_copy_mode(false);
        }
        self.background_launches.retain(|&id| id != pane);
        if self.files.as_ref().is_some_and(|f| f.pane == pane) {
            self.close_files();
        }
        self.ssh_forward_form.take_if(|form| form.pane == pane);
        self.ssh_auth_paste.take_if(|(_, target, _, _)| *target == pane);
        self.overlay.take_if(|overlay| overlay.kind == OverlayKind::SshPorts(pane));
        if self.search.as_ref().is_some_and(|s| s.pane == pane) {
            self.close_search();
        }
        self.pane_rename.take_if(|edit| edit.pane == pane);
        self.cancel_session_input(pane);
    }

    pub(crate) fn update_pane_references(&mut self, old: PaneId, new: PaneId) {
        for reference in [&mut self.current_tab, &mut self.last_tab] {
            if *reference == Some(old) {
                *reference = Some(new);
            }
        }
    }

    pub(crate) fn remember_tab_origin(&mut self, pane: PaneId) {
        self.last_tab = Some(pane);
        self.current_tab = Some(pane);
    }

    pub(crate) fn remove_tab(&mut self, index: usize) {
        if self.close_mux_window(self.tabs[index].key) { return; }
        if let Some(state) = self.tab_state(index) {
            self.push_closed_tab(state);
        }
        let tab = self.tabs.remove(index);
        self.mru.remove(tab.key);
        for id in tab.root.panes() {
            self.release_pane(id);
        }
        self.after_tab_removed(index);
    }

    pub(crate) fn after_tab_removed(&mut self, index: usize) {
        self.cancel_tab_interactions();
        if self.tabs.is_empty() {
            if !self.close_window_if_no_tabs() {
                self.active = 0;
                self.mru.cancel();
                self.start_selected = 0;
                self.current_tab = None;
                self.drag = Drag::None;
                self.layout = Layout::default();
                self.chrome.tabs.clear();
                self.hover_link = None;
                self.close_overlay();
                self.close_confirm = None;
                self.paste_confirm = None;
                self.close_files();
                self.close_search();
                self.rename = None;
                self.menu = None;
                self.settings = None;
                self.settings_stash = None;
                self.tab_toast = None;
                self.broadcast = None;
            }
            self.dirty = true;
            return;
        }
        if self.active > index || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        self.dirty = true;
    }

    pub fn close_tab(&mut self, index: usize) {
        if index < self.tabs.len() {
            self.remove_tab(index);
        }
    }

    pub fn close_all(&mut self) {
        self.pending_closes.clear();
        self.multiplexers = Default::default();
        self.session_search = Default::default();
        self.cancel_quick_selection();
        self.effects.extend(self.panes.iter().filter(|(_, p)| p.exited.is_none()).map(|(&pane, p)| Effect::Kill { pane, host_id: p.host_id }));
        self.panes.clear();
        self.floating = None;
        self.ssh_auth.clear();
        self.ssh_forwards.clear();
        self.ssh_forward_form = None;
        self.background_launches.clear();
        self.tabs.clear();
        self.workspace = None;
        self.workspace_info = Default::default();
        self.workspaces.clear();
    }

    pub(crate) fn replace_workspace(&mut self, mut next: crate::workspaces::Workspace) -> crate::workspaces::Workspace {
        self.mru.cancel();
        std::mem::swap(&mut self.workspace, &mut next.name);
        std::mem::swap(&mut self.workspace_info, &mut next.info);
        std::mem::swap(&mut self.tabs, &mut next.tabs);
        std::mem::swap(&mut self.active, &mut next.active);
        std::mem::swap(&mut self.closed_tabs, &mut next.closed_tabs);
        std::mem::swap(&mut self.mru, &mut next.mru);
        std::mem::swap(&mut self.last_tab, &mut next.last_tab);

        self.current_tab = self.focused_pane();
        self.overlay = None;
        self.session_search = Default::default();
        self.cancel_quick_selection();
        self.close_search();
        self.close_files();
        self.stop_rearranging();
        self.blur_sidebar();
        self.config_editor.cancel_paste();
        if let Some(page) = self.settings.as_mut() {
            page.cancel_vault_input();
        }
        self.settings = None;
        self.settings_stash = None;
        self.rename = None;
        self.pane_rename = None;
        self.pane_profile_probe = None;
        self.ssh_forward_form = None;
        self.paste_confirm = None;
        self.close_confirm = None;
        self.paste_editor = None;
        self.menu = None;
        self.broadcast = None;
        self.drag = Drag::None;
        self.last_click = None;
        self.layout = Layout::default();
        self.chrome.tabs.clear();
        self.tab_strip = Default::default();
        self.hover_link = None;
        self.preedit = Preedit::default();
        self.start_selected = 0;
        self.reset_animations();
        self.track_tab();
        self.prompt_pending_serial();
        next
    }

    pub fn activate(&mut self, index: usize) {
        if let Some(tab) = self.tabs.get_mut(index) {
            tab.activity.visit();
            if tab.command_watch == crate::close::CommandWatch::Finished {
                tab.command_watch = Default::default();
                self.dirty = true;
            }
        }
        if index < self.tabs.len() && index != self.active {
            self.menu = None;
            self.reset_shortcut();
            if self.global_transfers_open() && self.files.is_some() { self.close_files(); }
            self.active = index;
            self.mru.visit(self.tabs[index].key);
            self.overlay = None;
            self.cancel_scheme_preview();
            self.session_search = Default::default();
            self.cancel_quick_selection();
            self.update_announcer(self.clock());
            self.reset_blink();
            self.dirty = true;
        }
    }

    fn cycle(&mut self, delta: isize) {
        let n = self.tabs.len() as isize;
        if n == 0 {
            return;
        }
        let next = self.active as isize + delta;
        let next = if self.config.appearance.cycle_tabs { next.rem_euclid(n) } else { next.clamp(0, n - 1) };
        self.activate(next as usize);
    }

    fn move_tab(&mut self, delta: isize) {
        let to = self.active as isize + delta;
        if to >= 0 && self.can_move_tab(self.active, to as usize) {
            self.tabs.swap(self.active, to as usize);
            self.active = to as usize;
            self.dirty = true;
        }
    }

    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    pub fn window_frame(&self) -> crate::config::WindowFrame { self.frame_override.unwrap_or(self.config.appearance.window_frame) }

    pub fn tab_bar_hidden(&self) -> bool {
        if self.window_frame() == crate::config::WindowFrame::None { return true; }
        if self.fullscreen && !self.config.appearance.tabs_in_fullscreen {
            return true;
        }
        if let Some(hidden) = self.tab_bar_override {
            return hidden;
        }
        match self.config.appearance.tab_bar {
            crate::config::TabBar::Always => false,
            crate::config::TabBar::Auto => self.tabs.len() < 2,
            crate::config::TabBar::Never => true,
        }
    }

    pub fn set_fullscreen(&mut self, fullscreen: bool) {
        if self.fullscreen != fullscreen {
            self.fullscreen = fullscreen;
            self.dirty = true;
        }
    }

    pub(crate) fn tab_color(&self, index: usize) -> Option<aster_gfx::render::Color> {
        let tab = self.tabs.get(index)?;
        let hex = tab.color.as_deref().or_else(|| {
            let pane = self.panes.get(&tab.focus)?;
            let rule = pane.tab_rule.index.and_then(|i| self.config.tab_rules.get(i)).and_then(|r| r.color.as_deref());
            self.tab_style_value(pane.profile.color.as_deref(), rule)
        })?;
        aster_vt::schemes::parse_hex(hex).map(crate::theme::color)
    }

    pub fn tab_title(&self, index: usize) -> String {
        let Some(tab) = self.tabs.get(index) else { return String::new() };
        self.title_for_tab(tab)
    }

    pub(crate) fn title_for_tab(&self, tab: &Tab) -> String {
        let mut title = String::new();
        self.write_tab_title(tab, &mut title);
        title
    }

    pub(crate) fn public_tab_title(&self, tab: &Tab) -> String {
        if self.panes.get(&tab.focus).is_none_or(|p| !p.profile.private) {
            return self.title_for_tab(tab);
        }
        let Some(pane) = tab.root.panes().into_iter().filter_map(|id| self.panes.get(&id)).find(|p| !p.profile.private) else { return String::new() };
        pane.title.clone().unwrap_or_else(|| pane.profile.name.clone())
    }

    pub(crate) fn write_tab_title(&self, tab: &Tab, out: &mut String) {
        if tab.focus == SETTINGS_PANE {
            out.push_str(crate::i18n::t("Settings"));
            return;
        }
        if let Some(t) = &tab.title {
            out.push_str(t);
            return;
        }
        let Some(pane) = self.panes.get(&tab.focus) else { return };
        let base = pane.title.as_deref().unwrap_or(&pane.profile.name);
        if pane.profile.private && !pane.profile.viewer {
            crate::i18n::append(out, crate::i18n::t("Private: {title}"), &[("title", base)]);
        } else if pane.profile.elevated {
            crate::i18n::append(out, crate::i18n::t("Administrator: {title}"), &[("title", base)]);
        } else {
            out.push_str(base);
        }
    }

    pub(crate) fn write(&mut self, pane: PaneId, bytes: Vec<u8>) {
        if self.input_blocked(pane) { return; }
        if self.mux_source(pane) == Some(pane) { return; }
        let Some(p) = self.panes.get_mut(&pane) else { return };
        if !p.accepts_text() {
            return;
        }
        if p.exited.is_some() {
            if p.reconnects_on_key() {
                self.restart_session(pane);
            } else if p.task_launch.is_none() && !p.profile.viewer {
                self.close_pane(pane);
            }
            return;
        }
        if self.config.terminal.scroll_on_input {
            let mut t = p.terminal.lock();
            if t.display_offset() > 0 {
                t.scroll(Scroll::Bottom);
                self.dirty = true;
            }
        }
        let queued = p.pending.is_some();
        if queued {
            p.queued.extend_from_slice(&bytes);
        }
        self.note_input(pane, &bytes);
        self.reset_blink();
        if !queued {
            self.effects.push(Effect::Write { pane, origin: Some(pane), bytes });
        }
    }

    fn clear_terminal(&mut self) {
        let Some(pane) = self.focused_pane() else { return };
        let Some(p) = self.panes.get(&pane) else { return };
        let mut t = p.terminal.lock();
        let idle = p.exited.is_none() && !t.shell_command_running() && !t.private_input() && !t.mode().contains(TermMode::ALT_SCREEN);
        let local = idle && p.profile.is_local() && !p.profile.viewer;
        let name = p.profile.command.rsplit(['/', '\\']).next().unwrap_or_default().to_ascii_lowercase();
        let editor = local && matches!(name.as_str(), "bash" | "zsh" | "fish" | "ksh") && p.status.program.is_none() && !p.read_only;
        let kind = aster_proto::quote::shell_kind(&name);
        let line_editor = local && kind == aster_proto::quote::ShellKind::PowerShell && t.transport_repaints() && p.status.program.is_none() && !p.read_only;
        t.clear_display(!editor && !line_editor);
        drop(t);
        if editor {
            self.write(pane, vec![0x0c]);
        } else if line_editor {
            self.write(pane, CONSOLE_CLEAR_SCREEN_KEY.to_vec());
        }
        self.dirty = true;
    }

    pub(crate) fn write_focused(&mut self, bytes: Vec<u8>) {
        if self.broadcasting() {
            for p in self.broadcast_targets() {
                self.write(p, bytes.clone());
            }
            return;
        }
        if let Some(p) = self.focused_pane() {
            self.write(p, bytes);
        }
    }

    fn broadcasting(&self) -> bool {
        self.broadcast.is_some() && self.visible_floating().is_none()
    }

    pub(crate) fn broadcast_targets(&self) -> Vec<PaneId> {
        let tabs = match self.broadcast {
            None => return Vec::new(),
            Some(Broadcast::Tab) => self.tabs.get(self.active).map_or(&[][..], std::slice::from_ref),
            Some(Broadcast::AllTabs) => self.tabs.as_slice(),
        };
        let mut targets = Vec::new();
        for tab in tabs { tab.root.collect(&mut targets); }
        targets.retain(|pane| self.broadcast_live(*pane));
        targets
    }

    fn broadcast_live(&self, pane: PaneId) -> bool {
        self.panes.get(&pane).is_some_and(|p| p.exited.is_none())
    }

    pub(crate) fn broadcast_hint(&self, pane: PaneId) -> bool {
        self.broadcast.is_some() && self.floating.is_none_or(|f| f.pane != pane) && self.broadcast_live(pane)
    }

    fn toggle_broadcast(&mut self, scope: Broadcast) {
        self.broadcast = if self.broadcast == Some(scope) { None } else { Some(scope) };
        self.dirty = true;
    }

    fn mode(&self) -> TermMode {
        #[cfg(test)]
        tests::MODE_READS.set(tests::MODE_READS.get() + 1);
        self.focused_pane().and_then(|p| self.panes.get(&p)).map(|p| p.terminal.lock().mode()).unwrap_or(TermMode::empty())
    }

    pub fn paste_vault(&mut self, input: u64, text: String) {
        if self.vault_prompt.is_some() {
            if input == self.vault_input_id {
                self.vault_prompt_text(&text);
            }
            return;
        }
        if self.ssh_auth_pasted(input, &text) { return; }
        if input == self.vault_input_id && self.settings.as_ref().is_some_and(|p| p.editing_passphrase() || p.editor.as_ref().is_some_and(|e| e.password_focused())) {
            self.settings_text(&text);
        }
    }

    pub fn paste_path(&mut self, path: &str) {
        if path.is_empty() || path.chars().any(char::is_control) || self.offered_pane().is_some() {
            return;
        }
        if self.focused_pane().and_then(|pane| self.panes.get(&pane)).is_none_or(|pane| pane.exited.is_some()) {
            self.open_default_tab();
            self.track_tab();
        }
        if let Some((id, pane)) = self.focused_pane().and_then(|id| self.panes.get(&id).map(|pane| (id, pane))) {
            let text = dropped_text(&pane.profile, &[path.to_owned()]);
            let bytes = paste_bytes_with_controls(&text, self.paste_mode(), false, self.config.terminal.paste_raw_controls);
            self.write(id, bytes);
        }
    }

    pub(crate) fn normalize_paste(&self, text: String) -> String {
        if self.config.terminal.paste_newlines_as_spaces && text.contains(['\r', '\n']) {
            text.replace("\r\n", " ").replace(['\r', '\n'], " ")
        } else { text }
    }

    pub fn startup_paste_ready(&self) -> bool {
        self.overlay.is_none() && !self.ssh_auth_active() && self.focused_pane().is_some_and(|id| {
            self.panes.get(&id).is_some_and(|p| p.accepts_text() && !p.read_only && p.exited.is_none()) && self.mux_source(id) != Some(id)
        })
    }

    pub fn paste(&mut self, text: String) {
        if text.is_empty() || self.quick_selection.is_some() {
            return;
        }
        if self.ssh_forward_form_text(&text) || self.config_editor_text(&text) { return; }
        let text = self.normalize_paste(text);
        if self.primary.editing() && self.replace_field_selection(&text.replace(['\r', '\n'], " ")) { return; }
        if let Some(o) = self.overlay.as_mut() {
            o.insert(&text.replace(['\r', '\n'], " "));
            self.dirty = true;
            self.session_search_edited();
            return;
        }
        if self.rename.is_some() {
            return self.rename_text(&text.replace(['\r', '\n'], " "));
        }
        if self.pane_rename.is_some() {
            return self.pane_rename_text(&text.replace(['\r', '\n'], " "));
        }
        if self.global_transfers_open() {
            return;
        }
        if self.files.is_some() {
            return self.files_text(&text.replace(['\r', '\n'], " "));
        }
        if self.settings.is_some() {
            return self.settings_text(&text.replace(['\r', '\n'], " "));
        }
        if self.sidebar_focused() {
            return self.sidebar_text(&text.replace(['\r', '\n'], " "));
        }
        if self.rearranging() {
            return;
        }
        if self.ssh_auth_active() { return; }
        if let Some(pane) = self.offered_pane() {
            if let Some((PaneTransfer::AwaitingFiles | PaneTransfer::DebugPath { .. }, p)) = self.offers.get_mut(&pane) {
                p.push_str(text.lines().next().unwrap_or_default());
            }
            self.dirty = true;
            return;
        }
        if self.search_paste(&text) {
            return;
        }
        self.paste_terminal(text);
    }

    pub(crate) fn paste_terminal(&mut self, text: String) {
        if self.tabs.is_empty() { return; }
        if !self.broadcasting() && self.focused_pane().is_some_and(|id| self.input_blocked(id)) { return; }
        let targets: Vec<_> = self.paste_targets().into_iter().filter_map(|id| {
            if self.input_blocked(id) { return None; }
            self.pane_paste_mode(id).map(|mode| (id, mode))
        }).collect();
        if targets.is_empty() { return; }
        let bracketed = targets.iter().all(|(_, mode)| mode.contains(TermMode::BRACKETED_PASTE));
        if let Some(reason) = self.needs_paste_warning(&text, bracketed) {
            return self.ask_paste_for(text, reason, targets.into_iter().map(|(id, _)| id).collect(), false);
        }
        if targets.len() == 1 && text.len() <= crate::paste_stream::THRESHOLD {
            let (pane, mode) = targets[0];
            if self.panes.get(&pane).is_some_and(|p| !p.files_only) {
                let terminal = &self.config.terminal;
                self.write(pane, crate::keys::paste_bytes_with_controls(&text, mode, terminal.trim_whitespace_on_paste, terminal.paste_raw_controls));
            }
            return;
        }
        let mut batch = crate::paste_stream::Batch::new(&text, 0, 0);
        for (pane, mode) in targets { batch.send_with_mode(self, pane, mode); }
    }

    pub(crate) fn paste_mode(&self) -> TermMode {
        let mut mode = self.mode();
        if !self.config.terminal.bracketed_paste {
            mode.remove(TermMode::BRACKETED_PASTE);
        }
        mode
    }

    pub(crate) fn paste_targets(&self) -> Vec<PaneId> {
        if self.broadcasting() { self.broadcast_targets() } else { self.focused_pane().into_iter().collect() }
    }

    pub(crate) fn pane_paste_mode(&self, pane: PaneId) -> Option<TermMode> {
        if self.mux_source(pane) == Some(pane) { return None; }
        let mut mode = self.panes.get(&pane).filter(|p| !p.files_only)?.terminal.lock().mode();
        if !self.config.terminal.bracketed_paste { mode.remove(TermMode::BRACKETED_PASTE); }
        Some(mode)
    }

    pub(crate) fn send_paste(&mut self, pane: PaneId, text: &str, chars: usize, delay_ms: u32) {
        crate::paste_stream::Batch::new(text, chars, delay_ms).send(self, pane);
    }

    pub(crate) fn stream_paste_payload(&mut self, pane: PaneId, payload: String, bracketed: bool, chars: usize, delay_ms: u32) {
        self.stream_shared_paste(pane, Arc::new(payload), bracketed, chars, delay_ms);
    }

    pub(crate) fn stream_shared_paste(&mut self, pane: PaneId, payload: Arc<String>, bracketed: bool, chars: usize, delay_ms: u32) {
        if self.input_blocked(pane) { return; }
        let Some(p) = self.panes.get(&pane) else { return };
        if !p.accepts_text() || p.exited.is_some() { return; }
        if self.config.terminal.scroll_on_input { p.terminal.lock().scroll(Scroll::Bottom); }
        self.note_input(pane, payload.as_bytes());
        let (job, progress) = crate::paste_stream::PasteJob::new(payload, bracketed, chars, Duration::from_millis(delay_ms.into()));
        let p = self.panes.get_mut(&pane).unwrap();
        p.paste_progress.push_back(progress);
        let effect = Effect::StreamPaste { pane, origin: pane, job };
        if p.pending.is_some() {
            if !p.queued.is_empty() { p.queued_inputs.push(Effect::Write { pane, origin: Some(pane), bytes: std::mem::take(&mut p.queued) }); }
            p.queued_inputs.push(effect);
        } else { self.effects.push(effect); }
        self.dirty = true;
        self.reset_blink();
        self.schedule_timer();
    }

    fn ring(&mut self, pane: PaneId) {
        let kind = self.config.terminal.bell;
        if kind == Bell::Off {
            return;
        }
        if !self.focused && self.config.terminal.bell_attention {
            self.effects.push(Effect::Attention);
        }
        let now = Instant::now();
        if self.last_bell.is_some_and(|t| now.duration_since(t) < BELL_GAP) {
            return;
        }
        self.last_bell = Some(now);
        self.bell_pane = Some(pane);
        match kind {
            Bell::Audible => self.effects.push(Effect::Beep),
            _ => self.flash_bell(),
        }
    }

    #[cfg(test)]
    pub(crate) fn last_bell_reset(&mut self) {
        self.last_bell = None;
    }

    pub fn flash_bell(&mut self) {
        if let Some(pane) = self.bell_pane {
            if self.animations() {
                self.bell = Some((pane, self.clock()));
                self.dirty = true;
            } else if self.focused {
                self.effects.push(Effect::Attention);
            }
        }
    }

    pub(crate) fn bell_alpha(&self, pane: PaneId, now: Instant) -> f32 {
        self.bell.filter(|(p, _)| *p == pane && self.animations())
            .map_or(0.0, |(_, at)| 1.0 - crate::motion::eased(at, now, BELL_FLASH))
    }

    fn copy(&mut self) -> bool {
        let Some(pane) = self.focused_pane() else { return false };
        self.copy_from(pane, false)
    }

    fn copy_from(&mut self, pane: PaneId, finished: bool) -> bool {
        let Some(shared) = self.terminal(pane).cloned() else { return false };
        let terminal = shared.lock();
        let mask = self.selection_mask(&terminal);
        let text = match mask.bounded_text(&terminal, crate::clipboard::COPY_LIMIT) {
            Ok(Some(text)) => text,
            Ok(None) => return false,
            Err(()) => {
                drop(terminal);
                self.toast(crate::i18n::t("Selection exceeds the clipboard limit").into(), TOAST);
                return true;
            }
        };
        let copy = !finished || self.config.terminal.copy_on_select;
        let styled = copy && self.config.terminal.copy_as_html;
        let snapshot = styled.then(|| crate::clipboard::StyledSelection::capture(&terminal, &self.pane_palette(pane), &mask,
            crate::clipboard::COPY_LIMIT.saturating_sub(text.len()))).flatten();
        drop(terminal);
        if !copy {
            self.effects.push(Effect::SetPrimarySelection(text));
            return true;
        }
        if finished { self.effects.push(Effect::SetPrimarySelection(text.clone())); }
        if let Some(selection) = snapshot {
            self.effects.push(Effect::SetClipboardHtml { text, html: selection.html() });
        } else {
            if styled {
                self.toast(crate::i18n::t("Formatting exceeds the clipboard limit. Copying plain text.").into(), Duration::from_secs(5));
            }
            self.effects.push(Effect::SetClipboard(text));
        }
        true
    }

    fn clear_selection(&mut self, pane: PaneId) {
        if let Some(p) = self.panes.get(&pane) {
            p.terminal.lock().clear_selection();
            self.dirty = true;
        }
    }

    fn scroll_focused(&mut self, s: Scroll) {
        if let Some(p) = self.focused_pane().and_then(|p| self.panes.get(&p)) {
            p.terminal.lock().scroll(s);
            self.dirty = true;
        }
    }

    fn navigate(&mut self, side: Side) {
        let Some(focus) = self.focused_pane() else { return };
        if let Some(next) = neighbor(&self.layout, focus, side) {
            self.focus_pane(next);
        }
    }

    pub(crate) fn focus_pane(&mut self, pane: PaneId) {
        if self.copy_mode.is_some_and(|mode| mode.pane != pane) {
            self.stop_copy_mode(false);
        }
        if let Some(floating) = self.visible_floating() {
            if floating == pane {
                return;
            }
            self.hide_floating();
        }
        if let Some(tab) = self.tabs.get_mut(self.active) {
            if tab.root.reveal_stack(pane) { self.dirty = true; }
            if tab.root.contains(pane) && tab.focus != pane {
                tab.focus = pane;
                if tab.zoomed.is_some() { tab.zoomed = Some(pane); }
                self.update_announcer(self.clock());
                self.reset_blink();
                self.dirty = true;
            }
        }
    }

    fn step_pane(&mut self, delta: isize) {
        let Some(tab) = self.tabs.get(self.active) else { return };
        let order = tab.root.panes();
        let at = order.iter().position(|p| *p == tab.focus).unwrap_or(0) as isize;
        let next = order[(at + delta).rem_euclid(order.len() as isize) as usize];
        self.focus_pane(next);
    }

    pub fn run(&mut self, action: Action) {
        use Action::*;
        match action {
            CommandSelector => self.open_overlay(OverlayKind::Commands),
            TabSwitcher => self.open_overlay(OverlayKind::Tabs),
            ProfileSelector => self.open_overlay(OverlayKind::Profiles),
            OpenProfile(id) => self.open_profile_by_id(&id),
            Extension { extension, command } => self.run_extension(extension, command),
            SelectProfileSection(section) => self.open_filtered_profiles(crate::picker::ProfileFilter::Section(section)),
            OpenProfileGroup(id) => self.request_profile_group(&id),
            SelectProfileGroup(id) => self.open_filtered_profiles(crate::picker::ProfileFilter::Group(&id)),
            Search => self.open_search(),
            SearchSessions => self.open_session_search(),
            GitDiff => self.open_git_diff(),
            FindFile => self.open_file_finder(),
            QuickSelect => self.start_quick_selection(false),
            QuickOpen => self.start_quick_selection(true),
            PreviousPrompt => self.jump_shell_prompt(true),
            NextPrompt => self.jump_shell_prompt(false),
            CopyCommandOutput => self.copy_shell_command_output(),
            SelectCommand | SelectOutput | CopyCommandText => self.marked_command_action(action),
            CopyCommandAndOutput | SaveCommandOutput | RunCommandAgain => self.current_block_action(action),
            SearchCommandHistory => self.search_history(),
            CommandHistory => {
                if let Some(pane) = self.focused_pane() {
                    self.close_search();
                    self.open_overlay(OverlayKind::CommandHistory(pane));
                }
            }
            NewWorkspace => self.open_workspace_name(false),
            RenameWorkspace => self.open_workspace_name(true),
            SwitchWorkspace => self.open_overlay(OverlayKind::Workspaces),
            DeleteWorkspace => self.open_overlay(OverlayKind::DeleteWorkspace),
            StackPanes if self.focused_pane().is_some_and(|p| self.multiplexers.routes.contains_key(&p)) => {},
            StackPanes => self.toggle_stack(),
            StackNext => { self.step_stack(1); }
            StackPrevious => { self.step_stack(-1); }
            RewindScreen => self.open_rewind(),
            MovePaneToWindow => self.request_pane_windows(),
            Overview => self.open_overview(),
            ToggleWorkspacesPanel => {
                self.list_motion.workspaces = Default::default();
                self.workspace_panel = if self.workspace_panel.is_none() { Some(0) } else { None };
                *self.workspace_index.get_mut() = Default::default();
                self.dirty = true;
            }
            EditWorkspaceNote | PinWorkspace | WorkspaceColor | WorkspaceProfile => self.workspace_action(crate::workspace_panel::Id(self.workspace.clone()), action),
            ToggleSnippetsPanel => self.toggle_snippet_panel(),
            ManageSnippets => self.manage_snippets(),
            SaveSelectionAsSnippet => self.save_selection_as_snippet(),
            RerunTask => self.rerun_task(),
            SelectColorScheme => self.open_overlay(OverlayKind::Schemes),
            SetTabColor => self.open_overlay(OverlayKind::TabColors),
            SerialSpeed => {
                if let Some(pane) = self.serial_pane() {
                    self.open_overlay(OverlayKind::SerialSpeed(pane));
                }
            }
            SerialBreak => {
                if let Some(pane) = self.serial_pane() {
                    self.effects.push(Effect::SerialControl { pane, control: SerialControl::Break });
                }
            }
            ReportProblem => self.effects.push(Effect::Open(report_url())),
            OpenRepository => self.effects.push(Effect::Open("https://github.com/brano-san/Aster".into())),
            HelpTranslate => self.effects.push(Effect::Open("https://github.com/brano-san/Aster/tree/HEAD/crates/aster-core/locales".into())),
            DebugSaveState | DebugCopyOutput | DebugPasteOutput | DebugLoadOutput | DebugLoadState => {
                if let Some(pane) = self.focused_pane().filter(|id| self.panes.contains_key(id)) {
                    match action {
                        DebugSaveState => {
                            let text = self.panes[&pane].terminal.lock().debug_dump();
                            self.push(Effect::SaveState { pane, text: self.redact_output(text) });
                        }
                        DebugCopyOutput => self.push(Effect::CopyRawOutput(pane)),
                        DebugPasteOutput => self.push(Effect::RequestTargetedPaste(crate::input::PasteTarget::DebugOutput(pane))),
                        _ if self.transfer(pane) == PaneTransfer::None => {
                            self.transfer_offered(pane, PaneTransfer::DebugPath { fixture: action == DebugLoadState });
                        }
                        _ => {}
                    }
                }
            }
            DebugPasteState => self.push(Effect::RequestTargetedPaste(crate::input::PasteTarget::DebugFixture)),
            DebugCopyState => {
                if let Some(terminal) = self.focused_terminal() {
                    self.effects.push(Effect::SetClipboard(self.redact_output(terminal.lock().debug_dump())));
                }
            }
            StartLogging => self.set_session_logging(true),
            StopLogging => self.set_session_logging(false),
            DebugSaveOutput => {
                if let Some(pane) = self.focused_pane().filter(|p| self.panes.contains_key(p)) {
                    self.effects.push(Effect::SaveOutput { pane });
                }
            }
            DebugRecordFixture => self.open_fixture_recording_tab(),
            DebugSaveFixture => {
                if let Some(pane) = self.focused_pane().filter(|p| self.panes.contains_key(p)) {
                    self.effects.push(Effect::SaveFixture { pane });
                }
            }
            ExportBuffer => {
                if let Some(pane) = self.focused_pane() {
                    if let Some(terminal) = self.terminal(pane) {
                        let (text, archive) = { let vt = terminal.lock(); (vt.protected_buffer_text(), vt.archive_snapshot()) };
                        self.effects.push(Effect::ExportBuffer { pane, text, archive, patterns: self.secret_patterns.clone() });
                    }
                }
            }
            NotifyCommand => self.toggle_command_watch(),
            NotifyOutput => self.toggle_output_watch(),
            ApplyEnvSet => self.pick_env_set(),
            TypeSecret => self.start_type_secret(),
            TerminalInspector => self.open_inspector(),
            InspectorRecord | InspectorExport => {
                if let Some(pane) = self.focused_pane() { self.inspector_action(pane, action == InspectorExport); }
            }
            SaveWindowSnapshot => self.ask_snapshot_name(false),
            SaveAllWindowsSnapshot => self.ask_snapshot_name(true),
            ActivateKeyTable(name) => self.activate_key_table(name),
            RunMacro(index) => self.run_macro(index),
            NewPrivateTab => self.open_private_tab(),
            ToggleFloating => self.toggle_floating(),
            CopyMode => self.start_copy_mode(),
            ImportTerminalSettings => self.request_terminal_import(crate::terminal_import::Request::Discover),
            ImportColorSchemes => self.request_scheme_import(Vec::new()),
            ExportColorSchemes => self.export_schemes(),
            CycleLayout => self.cycle_layout(),
            NextHighlight => self.jump_highlight(false),
            PreviousHighlight => self.jump_highlight(true),
            ShowMatches => { if let Some(pane) = self.focused_pane() { self.open_overlay(OverlayKind::Matches(pane)); } }
            OpenOutputInSplit => self.open_output_in_split(),
            OpenBufferTab => self.open_buffer_in_tab(),
            NextBookmark => self.jump_bookmark(false),
            PreviousBookmark => self.jump_bookmark(true),
            OpenLog => self.effects.push(Effect::OpenLog),
            DiagnosticsReport => self.effects.push(Effect::DiagnosticsReport),
            EditEnvironment => self.edit_environment(),
            StartMenuShortcut => self.effects.push(Effect::StartMenuShortcut(!self.start_menu_shortcut)),
            InstallForUser => {
                if self.installation == crate::installation::State::Available {
                    self.effects.push(Effect::InstallForUser);
                }
            }
            DefaultTerminal(enable) => {
                if self.default_terminal.offers(enable) {
                    self.effects.push(Effect::DefaultTerminal(enable));
                }
            }
            OpenConfigFile => self.effects.push(Effect::OpenConfigFile),
            OpenConfigFolder => self.effects.push(Effect::OpenConfigFolder),
            ShowDefaultConfig => self.effects.push(Effect::ShowDefaultConfig),
            ApplicationsMenu(install) => self.effects.push(Effect::ApplicationsMenu(install)),
            WhatsNew => self.effects.push(Effect::Open(concat!("https://github.com/brano-san/Aster/releases/tag/v", env!("CARGO_PKG_VERSION")).into())),
            CheckForUpdates => self.check_updates(),
            ToggleTabBar => {
                if self.window_frame() != crate::config::WindowFrame::None && (!self.fullscreen || self.config.appearance.tabs_in_fullscreen) {
                    self.tab_bar_override = Some(!self.tab_bar_hidden());
                }
                self.dirty = true;
            }
            Settings => self.open_settings(),
            ManageProfiles => self.open_profile_settings(),
            ClearRecentProfiles => self.clear_recent(),
            MinimizeWindow => self.effects.push(Effect::Minimize),
            ToggleWindow => self.effects.push(Effect::ToggleWindow),
            ToggleMaximize => self.effects.push(Effect::ToggleMaximize),
            CloseWindow => self.request_close(crate::close::CloseTarget::Window),
            Quit => self.effects.push(Effect::Quit),
            RenameTab => self.start_rename(self.active),
            ToggleProfileSidebar => self.toggle_profile_sidebar(),
            RearrangePanes => self.toggle_rearrange(),
            PaneToTab => self.move_pane_to_tab(),
            RenamePane => {
                if let Some(pane) = self.focused_pane() {
                    self.start_pane_rename(pane);
                }
            }
            ChangePaneProfile => {
                if let Some(pane) = self.focused_pane().filter(|id| self.panes.contains_key(id)) {
                    self.open_overlay(OverlayKind::PaneProfile(pane));
                }
            }
            PinTab => self.toggle_pin(),
            SaveAsProfile => self.save_as_profile(false),
            SaveLayout => self.save_as_profile(true),
            OpenFiles => self.open_files(),
            SessionManager => self.open_session_manager(None),
            SessionInfo => self.request_session_info(),
            InstallShellIntegration | RemoveShellIntegration => self.preview_remote_hook(action == InstallShellIntegration),
            ShowCrashReport => { if self.crash.report.is_some() { self.open_overlay(OverlayKind::CrashReport); } }
            SftpTransfers => self.toggle_global_transfers(),
            FillPassword => {
                self.fill_password();
            }
            CloseOtherTabs => self.close_tabs_except(|i, active| i == active),
            CloseTabsToRight => self.close_tabs_except(|i, active| i <= active),
            CloseTabsToLeft => self.close_tabs_except(|i, active| i >= active),
            ToggleFullscreen => self.effects.push(Effect::ToggleFullscreen),
            ToggleChrome => {
                use crate::config::WindowFrame;
                self.frame_override = if self.frame_override.is_some() { None } else if self.window_frame() == WindowFrame::None { Some(WindowFrame::Custom) } else { Some(WindowFrame::None) };
                self.effects.push(Effect::WindowFrame(self.window_frame()));
                self.dirty = true;
            }
            NewTab => self.open_default_tab(),
            NewWindow => self.effects.push(Effect::NewWindow),
            CloseTab => self.close_tab_asking(self.active),
            DuplicateTab => {
                if let Some(p) = self.focused_pane().and_then(|p| self.panes.get(&p)).map(|p| p.source_profile.clone()) {
                    self.open_tab(p);
                }
            }
            NewAdminTab => {
                if let Some(p) = self.default_profile() {
                    self.open_admin_tab(p);
                }
            }
            DuplicateAsAdmin => {
                if let Some(p) = self.focused_pane().and_then(|p| self.panes.get(&p)).map(|p| p.source_profile.clone()) {
                    self.open_admin_tab(p);
                }
            }
            EqualizeSplits => {
                if let Some(tab) = self.tabs.get_mut(self.active) {
                    self.resizing |= tab.root.equalize() > 1;
                    self.dirty |= self.resizing;
                }
            }
            PaneResizeLeft => self.nudge_divider(Axis::Horizontal, -1.0),
            PaneResizeRight => self.nudge_divider(Axis::Horizontal, 1.0),
            PaneResizeUp => self.nudge_divider(Axis::Vertical, -1.0),
            PaneResizeDown => self.nudge_divider(Axis::Vertical, 1.0),
            ExplodeTab => self.explode_tab(),
            ToggleReadOnly => self.toggle_read_only(),
            BroadcastToTab => self.toggle_broadcast(Broadcast::Tab),
            BroadcastToAllTabs => self.toggle_broadcast(Broadcast::AllTabs),
            CombineTabs => self.combine_tabs(),
            ToggleLastTab => self.toggle_last_tab(),
            ReopenTab => self.reopen_tab(),
            UndoClose => { self.undo_close(); }
            NextTab => self.cycle(1),
            PreviousTab => self.cycle(-1),
            NextMruTab | PreviousMruTab => self.switch_mru(action, false),
            MoveTabLeft => self.move_tab(-1),
            MoveTabRight => self.move_tab(1),
            Tab(n) if self.tabs.is_empty() => {
                if let Some(&entry @ crate::start::Entry::Recent(_)) = self.start_page().entries.get(n as usize) {
                    self.launch_start_entry(entry);
                }
            }
            Tab(n) => self.activate(n as usize - 1),
            SplitRight => self.split(Side::Right),
            SplitBottom => self.split(Side::Bottom),
            SplitLeft => self.split(Side::Left),
            SplitTop => self.split(Side::Top),
            PaneNavUp => self.navigate(Side::Top),
            PaneNavDown => self.navigate(Side::Bottom),
            PaneNavLeft => self.navigate(Side::Left),
            PaneNavRight => self.navigate(Side::Right),
            PaneNavPrevious => self.step_pane(-1),
            PaneNavNext => self.step_pane(1),
            PaneNav(n) => {
                if let Some(tab) = self.tabs.get_mut(self.active) {
                    if let Some(pane) = n.checked_sub(1).and_then(|n| tab.root.reading_order(self.chrome.content).get(usize::from(n)).copied()) {
                        if tab.zoomed.is_some() { tab.zoomed = Some(pane); }
                        self.focus_pane(pane);
                    }
                }
            }
            SettingsTab(page) if page < crate::settings::PAGES.len() => {
                self.open_settings();
                self.show_settings_page(page);
            }
            SettingsTab(_) => {}
            ReconnectTab | DisconnectTab => {
                if let Some(pane) = self.focused_pane().filter(|id| self.panes.get(id).is_some_and(|p| !p.profile.is_local())) {
                    self.reset_session(pane, action == ReconnectTab);
                }
            }
            RestartSsh | RestartSerial | RestartTelnet => {
                let targets: Vec<_> = self.panes.iter().filter(|(_, p)| match action {
                    RestartSsh => p.profile.ssh.is_some(),
                    RestartSerial => p.profile.serial.is_some(),
                    _ => p.profile.socket.as_deref().and_then(|s| aster_proto::address::parse(s).ok())
                        .is_some_and(|a| a.protocol == aster_proto::address::Protocol::Telnet),
                }).map(|(&id, _)| id).collect();
                for pane in targets { self.restart_session(pane); }
            }
            RestartTab => {
                if let Some(pane) = self.focused_pane().filter(|id| self.panes.get(id).is_some_and(|p| p.retry_launch.is_some() && !p.profile.viewer)) {
                    self.request_pane_change(pane, crate::close::CloseTarget::Restart(pane));
                }
            }
            Home | End => {
                if let Some(key) = encode_key(if action == Home { Key::Home } else { Key::End }, Mods::NONE, self.mode()) {
                    self.write_focused(key.bytes);
                }
            }
            PreviousWord | NextWord => self.write_focused(crate::keys::word_motion(action == NextWord, cfg!(windows)).to_vec()),
            ViewRemoteFile => self.view_selected_file(),
            CopyRemotePath => self.copy_remote_paths(),
            OpenLink | CopyLink => {
                if let Some(link) = self.link_at(self.mouse.0, self.mouse.1) { self.use_link(link, action == CopyLink); }
            }
            InsertCorrection => { if let Some(id) = self.focused_pane() { self.correction_key(id, Key::Enter); } }
            ToggleSecretMask => self.toggle_secret_mask(),
            CopySecret => {
                if let Some(value) = self.secret_at(self.mouse.0, self.mouse.1) { self.push(Effect::SetClipboard(value.to_string())); }
            }
            CopyCurrentPath => self.copy_current_folder(),
            SwitchMetaOption => self.apply_setting("terminal.alt-is-meta", toml::Value::Boolean(!self.config.terminal.alt_is_meta)),
            PaneMaximize => {
                if let Some(tab) = self.tabs.get_mut(self.active) {
                    tab.zoomed = if tab.zoomed.is_some() || tab.root.panes().len() < 2 { None } else { Some(tab.focus) };
                    self.dirty = true;
                }
            }
            ClosePane => {
                if let Some(p) = self.focused_pane() {
                    self.request_close(crate::close::CloseTarget::Pane(p));
                }
            }
            Copy => {
                self.copy();
            }
            PasteSpecial => {
                let targets = self.paste_targets();
                self.edit_paste(String::new(), targets, true);
            }
            Paste => self.request_paste(),
            MoveWindow => self.push(Effect::MoveWindow),
            SelectText | SelectBlock | SelectWord | SelectLine => self.pointer_or_cursor_selection(&action),
            SelectAll => {
                if let Some(p) = self.focused_pane().and_then(|p| self.panes.get(&p)) {
                    let mut t = p.terminal.lock();
                    t.select_all();
                    if self.primary.enabled {
                        if let Some(text) = self.selection_mask(&t).text(&t) { self.effects.push(Effect::SetPrimarySelection(text)); }
                    }
                    self.dirty = true;
                }
            }
            Clear => self.clear_terminal(),
            ZoomIn => self.set_zoom(self.zoom + 1.0),
            ZoomOut => self.set_zoom(self.zoom - 1.0),
            ResetZoom => self.set_zoom(0.0),
            CtrlC => {
                if self.copy() {
                    if let Some(p) = self.focused_pane() {
                        self.clear_selection(p);
                    }
                } else {
                    self.write_focused(vec![3]);
                }
            }
            DeletePreviousWord => self.write_focused(vec![0x17]),
            DeleteNextWord => self.write_focused(b"\x1bd".to_vec()),
            DeleteLine => self.write_focused(vec![0x15]),
            InsertNewLine => self.write_focused(b"\x1b\r".to_vec()),
            ScrollToTop => self.scroll_focused(Scroll::Top),
            ScrollToBottom => self.scroll_focused(Scroll::Bottom),
            ScrollPageUp => self.scroll_focused(Scroll::PageUp),
            ScrollPageDown => self.scroll_focused(Scroll::PageDown),
            ScrollUp => self.scroll_focused(Scroll::Delta(1)),
            ScrollDown => self.scroll_focused(Scroll::Delta(-1)),
        }
        self.sync_chord_hint();
    }

    fn set_zoom(&mut self, zoom: f32) {
        let base = self.config.terminal.font_size;
        self.zoom = zoom.clamp(6.0 - base, 48.0 - base);
        self.dirty = true;
    }

    fn refresh_containers(&mut self) {
        if self.config.builtin_profiles.show && self.config.builtin_profiles.containers {
            self.effects.push(Effect::RefreshContainers);
        }
    }

    fn open_filtered_profiles(&mut self, filter: crate::picker::ProfileFilter<'_>) {
        if matches!(filter, crate::picker::ProfileFilter::Section(crate::picker::ProfileSection::Containers | crate::picker::ProfileSection::Local)) {
            self.refresh_containers();
        }
        self.reset_shortcut();
        let mut overlay = Overlay::new(OverlayKind::Profiles, self.filtered_profile_picks(filter));
        if let crate::picker::ProfileFilter::Section(section) = filter { overlay.profile_section = Some(section); }
        if let crate::picker::ProfileFilter::Group(group) = filter { overlay.profile_group = Some(group.to_owned()); }
        self.overlay = Some(overlay.with_quick_connect(None, self.quick_ssh().is_some()).opened(self.clock()));
        self.dirty = true;
    }

    pub(crate) fn open_overlay(&mut self, kind: OverlayKind) {
        self.cancel_scheme_preview();
        if kind.is_profile_picker() || kind == OverlayKind::WorkspaceProfile { self.refresh_containers(); }
        self.reset_shortcut();
        self.cancel_quick_selection();
        if !kind.searches_output() {
            self.session_search = Default::default();
        }
        self.list_motion.overlay = Default::default();
        let mut history_seq = 0;
        let items = match kind {
            OverlayKind::Commands => self.command_picks(),
            OverlayKind::Sessions => self.session_manager_rows(),
            OverlayKind::CrashRecovery | OverlayKind::CrashReport => self.crash_picks(kind == OverlayKind::CrashRecovery),
            OverlayKind::HttpsConflict => self.https_conflict_choices(),
            OverlayKind::ExtensionPermissions | OverlayKind::PaneWindows(_) | OverlayKind::SessionActions | OverlayKind::KillSession | OverlayKind::OpenGroup => Vec::new(),
            OverlayKind::Tabs => self.tab_picks().into_iter().chain(self.closed_tab_picks()).collect(),
            OverlayKind::FindFile(_) | OverlayKind::SessionSearch | OverlayKind::CommandOutput(..) => Vec::new(),
            OverlayKind::CommandHistory(pane) => {
                let (seq, items) = self.command_history_picks(pane);
                history_seq = seq;
                items
            }
            OverlayKind::Matches(pane) => self.matched_picks(pane),
            OverlayKind::SavedCommands(_) => Vec::new(),
            OverlayKind::EnvSets(pane) => self.env_picks(pane),
            OverlayKind::TypeSecret(_) => self.secret_picks(),
            OverlayKind::Workspaces | OverlayKind::DeleteWorkspace => self.workspace_picks(),
            OverlayKind::WorkspaceName { .. } | OverlayKind::AllWindowsSnapshotName | OverlayKind::SnapshotName | OverlayKind::SnippetName | OverlayKind::TransferCollision(_) | OverlayKind::MacroConfirm | OverlayKind::RenameSnippet | OverlayKind::DeleteSnippet | OverlayKind::Parameters | OverlayKind::ImportSchemes | OverlayKind::TerminalImport(_) => Vec::new(),
            OverlayKind::Profiles => self.profile_picks(),
            OverlayKind::TabProfiles => self.filtered_profile_picks(crate::picker::ProfileFilter::TabMenu),
            OverlayKind::PaneProfile(_) => self.filtered_profile_picks(crate::picker::ProfileFilter::SinglePane),
            OverlayKind::ProfileCreate => crate::profiles_page::profile_creation(),
            OverlayKind::ProfileTemplates => crate::profiles_page::profile_templates(),
            OverlayKind::ProfileIcons => crate::profiles_page::profile_icons(),
            OverlayKind::Schemes => self.available_schemes().map(|(s, _, source)| Pick {
                label: s.name.clone(), value: s.name, hint: source.unwrap_or_default().into(), ..Pick::default()
            }).collect(),
            OverlayKind::WorkspaceProfile => self.workspace_profile_picks(),
            OverlayKind::WorkspaceColor | OverlayKind::TabColors => TAB_COLORS.iter().map(|(name, hex)| Pick { label: crate::i18n::t(name).to_owned(), hint: hex.to_string(), value: hex.to_string(), ..Pick::default() }).collect(),
            OverlayKind::SerialPort(pane) => {
                self.effects.push(Effect::ListSerialPorts(pane));
                Vec::new()
            }
            OverlayKind::SerialSpeed(pane) => {
                self.overlay = Some(Overlay::serial_speed(pane).opened(self.clock()));
                self.dirty = true;
                return;
            }
            OverlayKind::SshKeys(_) => Vec::new(),
            OverlayKind::SshPorts(pane) => self.ssh_forward_picks(pane),
        };
        let mut overlay = Overlay::new(kind, items);
        overlay.history_seq = history_seq;
        if kind == OverlayKind::Profiles {
            overlay = overlay.with_quick_connect(Some(self.config.picker.quick_connect), self.quick_ssh().is_some());
        }
        if kind == OverlayKind::Schemes {
            let current = self.current_scheme();
            if let Some(at) = overlay.shown.iter().position(|(i, _)| overlay.items[*i].value.eq_ignore_ascii_case(current)) {
                overlay.select(at);
            }
            self.scheme_preview = Some((self.active_scheme_tab(), current.to_owned()));
        }
        self.overlay = Some(overlay.opened(self.clock()));
        if kind == OverlayKind::Commands { self.request_project_palette(); }
        if matches!(kind, OverlayKind::Commands | OverlayKind::Tabs) {
            self.start_tab_pick_probe();
        }
        self.dirty = true;
    }

    #[cfg(test)]
    pub(crate) fn choose(&mut self, kind: OverlayKind, value: String) {
        let action = self.overlay.as_ref().and_then(|o| o.items.iter().find(|p| p.value == value)).map(|p| p.action.clone()).unwrap_or_default();
        self.choose_row(kind, value, action);
    }

    pub(crate) fn choose_row(&mut self, kind: OverlayKind, value: String, action: crate::overlay::PickAction) {
        use crate::overlay::PickAction;
        match action {
            PickAction::OpenSnapshot(target) => return self.choose_snapshot(target, false),
            PickAction::ForgetSnapshot(target) => return self.choose_snapshot(target, true),
            PickAction::Macro(target) => return self.choose_macro(target),
            PickAction::Environment(target) => {
                if let OverlayKind::EnvSets(pane) = kind { self.apply_env_set(pane, target); }
                return;
            }
            PickAction::Profile(role) => return self.choose_profile_row(kind, role, &value),
            PickAction::Value => {}
        }
        if let OverlayKind::FindFile(pane) = kind { return self.choose_file_hit(pane, &value, false); }
        if let OverlayKind::SavedCommands(pane) = kind { return self.choose_saved_command(pane, &value, false, false); }
        if let OverlayKind::SshPorts(pane) = kind {
            return self.choose_ssh_forward(pane, &value);
        }
        if kind.searches_output() {
            self.choose_session_match(&value);
            return;
        }
        if self.overlay.as_ref().is_some_and(|o| o.workspace_target.is_some()) {
            return self.submit_workspace_edit(kind, &value);
        }
        if let OverlayKind::WorkspaceName { rename } = kind {
            return self.submit_workspace_name(rename, &value);
        }
        if kind == OverlayKind::Sessions && value.is_empty() { return; }
        if kind == OverlayKind::Commands && self.choose_project_command(&value) { return; }
        if matches!(kind, OverlayKind::RenameSnippet | OverlayKind::DeleteSnippet) { return self.submit_snippet_change(kind, &value); }
        if let OverlayKind::TransferCollision(id) = kind { return self.choose_transfer_conflict(id, &value); }
        if kind == OverlayKind::ExtensionPermissions {
            if let Some(grant) = self.overlay.take().and_then(|o| o.extension_grant) { self.push(Effect::Extension(crate::extensions::Request::Permissions(grant, value == "allow"))); }
            self.dirty = true;
            return;
        }
        if kind == OverlayKind::OpenGroup {
            let ids = self.overlay.take().unwrap().group_members;
            self.dirty = true;
            if value == "open" { self.launch_group(ids); }
            return;
        }
        if kind == OverlayKind::MacroConfirm { return self.answer_macro(value == "Yes"); }
        if kind == OverlayKind::Parameters { return self.focus_parameter(value.parse().ok(), false); }
        if kind == OverlayKind::SnippetName {
            return self.submit_snippet_name(&value);
        }
        if let OverlayKind::TypeSecret(pane) = kind {
            return self.choose_type_secret(pane, &value, false);
        }
        if matches!(kind, OverlayKind::TerminalImport(_)) { return self.choose_terminal_import(&value); }
        if kind == OverlayKind::ImportSchemes {
            return self.choose_import(&value);
        }
        if kind == OverlayKind::AllWindowsSnapshotName {
            let name = value.trim();
            if name.is_empty() { return; }
            if self.config.read_only() { return self.warn_read_only_config(); }
            self.overlay = None;
            self.push(Effect::SaveAllWindowsSnapshot(name.to_owned()));
            return;
        }
        if kind == OverlayKind::SnapshotName {
            return self.save_snapshot(&value);
        }
        self.overlay = None;
        self.dirty = true;
        match kind {
            OverlayKind::OpenGroup | OverlayKind::ExtensionPermissions | OverlayKind::WorkspaceProfile | OverlayKind::WorkspaceColor | OverlayKind::FindFile(_) | OverlayKind::TypeSecret(_) | OverlayKind::EnvSets(_) | OverlayKind::SavedCommands(_) => {}
            OverlayKind::ProfileCreate => self.create_profile_item(&value),
            OverlayKind::ProfileTemplates => self.edit_profile_template(&value),
            OverlayKind::SshKeys(_) => self.choose_ssh_key(value),
            OverlayKind::SshPorts(_) => {}
            OverlayKind::SessionSearch | OverlayKind::CommandOutput(..) | OverlayKind::WorkspaceName { .. } | OverlayKind::AllWindowsSnapshotName | OverlayKind::SnapshotName | OverlayKind::SnippetName | OverlayKind::TransferCollision(_) | OverlayKind::MacroConfirm | OverlayKind::RenameSnippet | OverlayKind::DeleteSnippet | OverlayKind::Parameters | OverlayKind::ImportSchemes | OverlayKind::TerminalImport(_) => {}
            OverlayKind::CommandHistory(pane) => self.search_command_output(pane, &value),
            OverlayKind::Matches(pane) => self.reveal_collected(pane, &value),
            OverlayKind::Workspaces => self.choose_workspace(&value),
            OverlayKind::DeleteWorkspace => self.request_workspace_delete(&value),
            OverlayKind::PaneWindows(pane) => {
                let target = if value == "new" { None } else if let Ok(id) = value.parse() { Some(id) } else { return };
                self.push(Effect::MovePaneWindow { pane, target, point: None });
            }
            OverlayKind::Sessions => self.choose_managed_session(&value),
            OverlayKind::HttpsConflict => self.resolve_https_conflict(&value),
            OverlayKind::CrashRecovery | OverlayKind::CrashReport => self.choose_crash_action(&value),
            OverlayKind::SessionActions | OverlayKind::KillSession => self.managed_session_action(&value),
            OverlayKind::ProfileIcons => self.set_profile_icon(value),
            OverlayKind::SerialPort(pane) => self.choose_serial_port(pane, &value),
            OverlayKind::SerialSpeed(pane) => {
                let Ok(baud) = value.parse() else { return };
                if let Some(launch) = self.panes.get_mut(&pane).and_then(|p| p.pending.as_mut()) {
                    if let (Some(at), Some(spec)) = (launch.baud_placeholder(), launch.serial.as_mut()) {
                        spec.replace_range(at..at + 1, &value);
                    }
                } else if self.serial_pane() == Some(pane) {
                    self.effects.push(Effect::SerialControl { pane, control: SerialControl::Baud(baud) });
                }
            }
            OverlayKind::Tabs => {
                self.choose_tab_pick(&value);
            }
            OverlayKind::Commands => {
                if self.choose_tab_pick(&value) || self.choose_snippet(&value, false) {
                    return;
                }
                if let Some(a) = Action::from_id(&value) {
                    self.run(a);
                }
            }
            OverlayKind::Profiles | OverlayKind::TabProfiles | OverlayKind::PaneProfile(_) => {}
            OverlayKind::TabColors => {
                if let Some(tab) = self.tabs.get_mut(self.active) {
                    tab.color = (!value.is_empty()).then_some(value);
                }
            }
            OverlayKind::Schemes => self.apply_scheme(value),
        }
    }

    pub(crate) fn preview_scheme(&mut self) {
        if self.config.read_only() { return; }
        let Some(o) = self.overlay.as_ref().filter(|o| o.kind == OverlayKind::Schemes) else { return };
        if let Some(v) = o.selected_value() {
            if !v.eq_ignore_ascii_case(self.current_scheme()) {
                let tab = self.scheme_preview.as_ref().map_or_else(|| self.active_scheme_tab(), |(tab, _)| *tab);
                self.scheme_preview = Some((tab, v));
                self.restyle();
            }
        }
    }

    pub(crate) fn close_overlay(&mut self) {
        if self.overlay.as_ref().is_some_and(|o| o.kind == OverlayKind::CrashRecovery) { return self.choose_crash_action("no"); }
        if self.overlay.as_ref().is_some_and(|o| matches!(o.kind, OverlayKind::SessionActions | OverlayKind::KillSession)) { return self.open_overlay(OverlayKind::Sessions); }
        if let Some(OverlayKind::TransferCollision(id)) = self.overlay.as_ref().map(|o| o.kind) { return self.choose_transfer_conflict(id, "cancel"); }
        if self.overlay.as_ref().is_some_and(|o| o.kind == OverlayKind::MacroConfirm) { return self.answer_macro(false); }
        self.session_search = Default::default();
        if let Some(OverlayKind::SerialSpeed(pane) | OverlayKind::SerialPort(pane)) = self.overlay.take().map(|o| o.kind) {
            if self.panes.get(&pane).is_some_and(|p| p.pending.is_some()) {
                self.close_pane(pane);
            }
        }
        self.cancel_scheme_preview();
        self.dirty = true;
    }

    fn overlay_key(&mut self, key: Key, mods: Mods) {
        if self.scroll_overlay_key(key) {
            return self.preview_scheme();
        }
        let Some(o) = self.overlay.as_mut() else { return };
        self.dirty = true;
        match key {
            Key::Escape => return self.close_overlay(),
            Key::Char(c @ ('V' | 'C')) if mods.alt && !mods.ctrl && matches!(o.kind, OverlayKind::CommandOutput(..)) => {
                self.swallow_chord = Some(key);
                self.toggle_output_filter(c == 'V');
            }
            Key::Tab | Key::Up | Key::Down if o.kind == OverlayKind::Parameters => self.focus_parameter(None, key == Key::Up || (key == Key::Tab && mods.shift)),
            Key::Enter if o.kind == OverlayKind::Parameters => self.submit_parameters(),
            Key::Delete if matches!(o.kind, OverlayKind::Workspaces | OverlayKind::DeleteWorkspace) => {
                if let Some(value) = o.selected_value() { self.request_workspace_delete(&value); }
            }
            Key::Char('C') if mods.ctrl && !mods.alt && !mods.meta && matches!(o.kind, OverlayKind::CommandHistory(_) | OverlayKind::CommandOutput(..)) => {
                self.swallow_chord = Some(key);
                let kind = o.kind;
                if let Some(value) = o.selected_value() {
                    if let OverlayKind::CommandHistory(pane) = kind {
                        self.copy_command_from_history(pane, &value);
                    } else if self.choose_session_match(&value) {
                        self.copy();
                    }
                }
            }
            Key::Char(c @ ('B' | 'E' | 'O')) if mods.ctrl && !mods.alt && !mods.meta && matches!(o.kind, OverlayKind::CommandHistory(_)) => {
                self.swallow_chord = Some(key);
                let kind = o.kind;
                if let (OverlayKind::CommandHistory(pane), Some(value)) = (kind, o.selected_value()) {
                    match c {
                        'B' => self.toggle_command_bookmark(pane, &value),
                        'E' => self.export_command_markdown(pane, &value),
                        _ if mods.shift => self.open_command_view(pane, &value, true),
                            _ => self.open_command_in_tab(pane, &value),
                    }
                }
            }
            Key::Up => o.step(-1),
            Key::Down => o.step(1),
            Key::PageUp => o.step(-8),
            Key::PageDown => o.step(8),
            Key::Backspace if o.kind == OverlayKind::Profiles && o.query_text().is_empty() => {
                let provider = o.quick_provider();
                let id = o.selected_pick().and_then(Pick::profile_id).map(str::to_owned);
                let address = id.and_then(|id| self.profile_edit_address(&id, provider));
                if let (Some(address), Some(o)) = (address, self.overlay.as_mut()) {
                    o.set_query(&address);
                }
            }
            Key::Backspace => {
                o.backspace(mods.ctrl);
                self.session_search_edited();
            }
            Key::Enter if mods.shift && matches!(o.kind, OverlayKind::Profiles | OverlayKind::TabProfiles) => {
                let Some(pick) = o.selected_pick() else { return };
                let crate::overlay::PickAction::Profile(role) = pick.action else { return };
                let value = pick.value.clone();
                if let Some(profile) = self.selected_profile(role, &value) {
                    self.overlay = None;
                    if self.profiles.iter().any(|p| p.id == profile.id) { self.note_recent(&profile.id); }
                    self.push(Effect::NewProfileWindow(Box::new(profile)));
                }
            }
            Key::Enter if mods.ctrl && o.kind == OverlayKind::Profiles => {
                let Some(pick) = o.selected_pick() else { return };
                let crate::overlay::PickAction::Profile(role) = pick.action else { return };
                let value = pick.value.clone();
                if let Some(p) = self.selected_profile(role, &value) {
                    self.overlay = None;
                    if self.profiles.iter().any(|entry| entry.id == p.id) { self.note_recent(&p.id); }
                    self.split_with(Side::Right, p);
                }
            }
            Key::Enter => {
                if let Some(v) = o.selected_value() {
                    let kind = o.kind;
                    if let OverlayKind::FindFile(pane) = kind { return self.choose_file_hit(pane, &v, mods.ctrl); }
                    if let OverlayKind::SavedCommands(pane) = kind { return self.choose_saved_command(pane, &v, mods.ctrl, mods.shift); }
                    if let OverlayKind::TypeSecret(pane) = kind {
                        return self.choose_type_secret(pane, &v, mods.shift);
                    }
                    if mods.shift && kind == OverlayKind::Commands && self.choose_snippet(&v, true) { return; }
                    let action = self.overlay.as_ref().and_then(Overlay::selected_pick).map(|p| p.action.clone()).unwrap_or_default();
                    self.choose_row(kind, v, action);
                }
            }
            Key::Char('V') if mods.ctrl => self.request_paste(),
            _ => {}
        }
        self.preview_scheme();
    }

    fn reset_animations(&mut self) {
        self.motion = false;
        self.list_motion = Default::default();
        self.bell = None;
        let now = self.clock();
        self.tab_toast.take_if(|toast| toast.tab_name || now >= toast.fade_at);
        self.reset_blink();
    }

    pub(crate) fn reset_blink(&mut self) {
        self.blink = crate::cursor_motion::Blink::new(self.clock());
        self.dirty = true;
    }

    pub(crate) fn terminal_has_focus(&self) -> bool {
        self.focused && self.pane_has_keys()
    }

    pub(crate) fn pane_has_keys(&self) -> bool {
        self.overview.is_none() && self.overlay.is_none() && self.quick_selection.is_none() && self.settings.is_none() && self.menu.is_none() && self.rename.is_none() && self.pane_rename.is_none() && self.paste_editor.is_none() && self.paste_confirm.is_none() && self.close_confirm.is_none() && self.files.is_none() && !self.global_transfers_open() && !self.sidebar_focused() && !self.rearranging()
    }

    pub(crate) fn cursor_blink_enabled(&self) -> bool {
        self.animations() && self.config.terminal.cursor_blink
    }

    pub(crate) fn cursor_blink(&self, now: Instant) -> (f32, bool) {
        let smooth = self.config.terminal.cursor_blink_style == crate::config::CursorBlinkStyle::Smooth;
        self.blink.sample(self.cursor_blink_enabled(), smooth, now)
    }

    pub(crate) fn finish_cursor_frame(&mut self, previous: Option<PaneId>, now: Instant) {
        if self.blink_pane.is_some() && self.blink_pane != previous {
            self.blink = crate::cursor_motion::Blink::new(now);
        }
    }

    fn blinking(&self) -> bool {
        self.blink_pane.is_some() && self.cursor_blink_enabled() && self.terminal_has_focus() && self.blink_pane == self.focused_pane()
    }

    pub fn on_timer(&mut self) {
        self.on_timer_at(self.clock());
    }

    fn on_timer_at(&mut self, now: Instant) {
        for pane in self.panes.values_mut() {
            self.dirty |= pane.resize_until.take_if(|until| *until <= now).is_some();
        }
        for p in self.panes.values_mut().filter(|p| !p.paste_progress.is_empty()) {
            p.paste_progress.retain(|progress| progress.fraction().is_some());
            self.dirty = true;
        }
        self.timer_due = None;
        self.dirty |= self.config_editor.poll(now, &self.wake);
        self.dirty |= self.image_deadline.take_if(|due| now >= *due).is_some();
        self.expire_closed(now);
        if self.document_cache.due.is_some_and(|due| now >= due) { self.document_cache.due = None; self.dirty = true; }
        self.dirty |= self.rewind.is_some();
        self.sync_chord_hint();
        self.dirty |= self.chord_hint.reveal(now);
        self.dirty |= self.setting_tip.reveal(now);
        self.request_session_search(now);
        self.request_pane_search(now);
        self.expire_table(now);
        self.advance_macro(now);
        self.show_transfer_conflict();
        self.offer_crash_recovery();
        self.offer_extension_grant();
        self.update_announcer(now);
        self.expire_workspace_offers(now);
        self.refresh_inspectors(now);
        self.update_pane_status(now);
        self.poll_foreground_programs(now);
        self.expire_shortcut_capture(now);
        self.poll_commands(now);
        if self.has_output_watch() {
            self.poll_background_activity(now);
        }
        self.poll_folder_timers(now);
        self.resume_connections(now);
        self.tick_selection_scroll(now);
        let animate = self.animations();
        if let Some(toast) = self.tab_toast.as_ref().filter(|toast| now >= toast.fade_at) {
            if now >= toast.expires(animate) {
                self.layers.forget_snapshot(crate::layers::Layer::Toast);
                self.tab_toast = None;
            }
            self.dirty = true;
        }
        if self.bell.is_some_and(|(_, t)| now.saturating_duration_since(t) >= BELL_FLASH) {
            self.bell = None;
            self.dirty = true;
        }
        if self.blinking() && self.blink.tick(now) {
            self.dirty = true;
        }
        self.schedule_timer_at(now);
    }

    fn resume_connections(&mut self, now: Instant) {
        for (&id, pane) in &mut self.panes {
            if pane.reconnect_at.take_if(|due| *due <= now).is_some() {
                let Some(launch) = pane.retry_launch.as_deref_mut() else { continue };
                launch.cols = pane.size.cols as u16;
                launch.rows = pane.size.rows as u16;
                pane.exited = None;
                pane.ssh_connecting = launch.ssh.is_some();
                if pane.ssh_connecting {
                    self.ssh_status.entry(id).or_default().connecting(true);
                }
                self.effects.push(Effect::Spawn { pane: id, launch: launch.clone(), terminal: pane.terminal.clone(), reconnecting: true });
                self.dirty = true;
            }
        }
    }

    pub fn prepare_serial_retry(&mut self, pane: PaneId) {
        if self.panes.get(&pane).is_none_or(|p| p.profile.serial.is_none()) { return; }
        self.flush_pane_events(pane);
        self.mux_event(pane, aster_vt::multiplexer::Event::Exit);
        self.cancel_session_input(pane);
        self.cancel_session_search(pane);
        self.remove_paste_target(pane);
        self.clear_command_watch(pane);
        self.end_session_state(pane);
        let options = self.options();
        let Some(p) = self.panes.get_mut(&pane) else { return };
        p.begin_generation(pane, options, None);
        p.title = None;
        p.queued.clear();
        p.queued_inputs.clear();
        self.dirty = true;
    }

    pub(crate) fn restart_session(&mut self, pane: PaneId) {
        self.reset_session(pane, true);
    }

    fn cancel_session_search(&mut self, pane: PaneId) {
        if self.search.as_ref().is_some_and(|s| s.pane == pane) { self.close_search(); }
    }

    fn reset_session(&mut self, pane: PaneId, restart: bool) {
        if self.panes.get(&pane).is_none_or(|p| p.retry_launch.is_none()) { return; }
        self.group_result(pane, true);
        self.mux_event(pane, aster_vt::multiplexer::Event::Exit);
        self.cancel_session_input(pane);
        self.cancel_session_search(pane);
        self.abandon_file_reads(pane);
        self.end_session_state(pane);
        let options = self.options();
        let Some(p) = self.panes.get_mut(&pane) else { return };
        let Some(launch) = p.retry_launch.as_ref() else { return };
        let ssh = launch.ssh.is_some();
        if p.exited.is_none() { self.effects.push(Effect::Kill { pane, host_id: p.host_id }); }
        p.host_id = None;
        p.disconnected = !restart;
        p.ssh_retry = Default::default();
        p.begin_generation(pane, options, launch.cwd.clone());
        p.title = None;
        p.queued.clear();
        p.queued_inputs.clear();
        if !restart && ssh {
            self.ssh_status.entry(pane).or_default().ended(crate::ssh_status::exit_reason(None), Instant::now(), None);
        }
        let now = Instant::now();
        p.reconnect_at = restart.then_some(now);
        if !restart {
            p.exited = Some(None);
            let notice = crate::i18n::t("Disconnected — Enter to reconnect");
            p.terminal.lock().feed(format!("\r\n{notice}\r\n").as_bytes());
        }
        self.dirty = true;
        self.remove_paste_target(pane);
        self.clear_command_watch(pane);
        self.end_file_transfers(pane);
        if self.files.as_ref().is_some_and(|page| page.pane == pane) { self.close_files(); }
        self.resume_connections(now);
    }

    pub(crate) fn can_rerun_task(&self, pane: PaneId) -> bool {
        self.panes.get(&pane).is_some_and(|pane| pane.task_launch.is_some() && pane.exited.is_some())
    }

    pub(crate) fn rerun_task(&mut self) {
        let Some(pane) = self.focused_pane().filter(|pane| self.can_rerun_task(*pane)) else { return };
        let options = self.options();
        let launch = self.panes[&pane].task_launch.as_deref().unwrap().clone();
        self.cancel_session_input(pane);
        self.cancel_session_search(pane);
        self.end_session_state(pane);
        let p = self.panes.get_mut(&pane).unwrap();
        p.begin_generation(pane, options, launch.cwd.clone());
        p.exited = None;
        p.title = None;
        p.host_id = None;
        p.queued.clear();
        p.queued_inputs.clear();
        p.pending = Some(launch);
        self.dirty = true;
    }

    pub fn on_event(&mut self, event: Event) {
        match event {
            Event::NativeKey { key, mut mods, pressed, details } => {
                if pressed && details.altgr && mods.ctrl && mods.alt && details.functional.is_none() && !details.text.is_empty()
                    && details.text.chars().all(|c| !c.is_control()) && self.mode().intersects(TermMode::KITTY_KEYBOARD_PROTOCOL) {
                    mods.ctrl = false;
                    mods.alt = false;
                }
                self.key_details = details;
                self.handle(Event::Key { key, mods, pressed });
                self.key_details = Default::default();
            }
            event => self.handle(event),
        }
        self.track_tab();
        self.sync_pointer_layer();
        self.sync_chord_hint();
        self.check_paste_focus();
    }

    pub(crate) fn track_tab(&mut self) {
        if !self.rearranging() {
            self.stop_rearranging();
        }
        let focused = self.focused_pane();
        if self.copy_mode.is_some_and(|mode| Some(mode.pane) != focused) { self.stop_copy_mode(false); }
        self.pane_rename.take_if(|edit| focused != Some(edit.pane));
        self.pane_profile_probe.take_if(|probe| focused != Some(probe.pane));
        if let Some(tab) = self.tabs.get_mut(self.active) {
            self.mru.visit(tab.key);
            tab.activity.visit();
        }
        let on = self.tabs.get(self.active).is_some_and(|t| t.focus == SETTINGS_PANE);
        if on && self.settings.is_none() {
            self.restore_settings_page();
            self.dirty = true;
        } else if !on && self.settings.is_some() {
            self.config_editor.cancel_paste();
            if let Some(page) = self.settings.as_mut() {
                page.cancel_vault_input();
            }
            self.settings_stash = self.settings.take();
            self.dirty = true;
        }
        if !self.tabs.iter().any(|t| t.focus == SETTINGS_PANE) {
            self.settings_stash = None;
        }
        let current = self.tabs.get(self.active).map(|t| t.focus);
        let same = match (current, self.current_tab) {
            (Some(now), Some(before)) => self.tabs[self.active].root.contains(before) || now == before,
            (now, before) => now == before,
        };
        if !same && (self.animations() || self.window_frame() == crate::config::WindowFrame::None) && self.tab_bar_hidden() && self.tabs.len() > 1 && self.current_tab.is_some() {
            let title = format!("{} / {}  {}", self.active + 1, self.tabs.len(), self.tab_title(self.active));
            self.tab_toast = Some(crate::notices::Toast::new(title, self.clock(), TOAST, true));
            self.dirty = true;
        }
        if !same {
            if let Some(before) = self.current_tab.filter(|p| self.panes.contains_key(p)) {
                self.last_tab = Some(before);
            }
        }
        if current != self.current_tab {
            self.sync_files_only();
            self.prompt_pending_serial();
            self.current_tab = current;
        }
    }

    fn nudge_divider(&mut self, axis: Axis, direction: f32) {
        let Some(tab) = self.tabs.get_mut(self.active) else { return };
        let delta = direction * self.config.panes.resize_step();
        if tab.zoomed.is_none() && tab.root.nudge(tab.focus, axis, delta) {
            self.resizing = true;
            self.dirty = true;
        }
    }

    fn explode_tab(&mut self) {
        if self.tabs.get(self.active).is_some_and(|t| self.multiplexers.routes.contains_key(&t.focus)) { return; }
        let Some(tab) = self.tabs.get_mut(self.active) else { return };
        let panes = tab.root.panes();
        let Some((&first, rest)) = panes.split_first() else { return };
        if rest.is_empty() {
            return;
        }
        let (focus, color, pinned) = (tab.focus, tab.color.clone(), tab.pinned);
        tab.exclude_output_panes(&self.panes, rest.iter().copied());
        tab.root = Node::Leaf(first);
        tab.focus = first;
        tab.zoomed = None;
        let at = self.active;
        for (i, &id) in rest.iter().enumerate() {
            self.tabs.insert(at + 1 + i, Tab { color: color.clone(), pinned, ..Tab::new(Node::Leaf(id), id) });
        }
        self.active = at + panes.iter().position(|p| *p == focus).unwrap_or(0);
        self.dirty = true;
    }

    fn combine_tabs(&mut self) {
        if self.tabs.iter().any(|t| self.multiplexers.routes.contains_key(&t.focus)) { return; }
        if self.tabs.iter().filter(|t| t.focus != SETTINGS_PANE).count() < 2 {
            return;
        }
        let active = self.tabs.get(self.active).map(|t| t.focus).filter(|f| *f != SETTINGS_PANE);
        let (settings, terminals): (Vec<Tab>, Vec<Tab>) = std::mem::take(&mut self.tabs).into_iter().partition(|t| t.focus == SETTINGS_PANE);
        let focus = active.unwrap_or(terminals[0].focus);
        let mut tabs = terminals.into_iter();
        let Some(first) = tabs.next() else { return };
        let mut combined = first;
        for tab in tabs.as_slice() {
            combined.include_output_tree(&self.panes, &tab.root);
        }
        combined.root = Node::combine_tabs(combined.root, tabs.map(|tab| tab.root));
        combined.focus = focus;
        combined.zoomed = None;
        self.tabs = std::iter::once(combined).chain(settings).collect();
        self.tabs.sort_by_key(|t| !t.pinned);
        self.active = self.tabs.iter().position(|t| t.focus == focus).unwrap_or(0);
        self.dirty = true;
    }

    fn toggle_last_tab(&mut self) {
        let Some(last) = self.last_tab else { return };
        if let Some(index) = self.tabs.iter().position(|t| t.root.contains(last)) {
            self.activate(index);
        }
    }

    fn reopen_tab(&mut self) {
        if !self.undo_close() { self.reopen_closed_tab(0); }
    }

    pub(crate) fn reopen_closed_tab(&mut self, n: usize) {
        let Some(index) = self.closed_tabs.len().checked_sub(1).and_then(|last| last.checked_sub(n)) else { return };
        let state = self.closed_tabs.remove(index);
        let root = self.build(&state.root);
        let order = root.panes();
        let focus = order.get(state.focus).or(order.first()).copied().unwrap_or(0);
        let at = self.tab_insert_index(state.pinned);
        self.tabs.insert(at, Tab { title: state.title, color: state.color, pinned: state.pinned, ..Tab::new(root, focus) });
        self.active = at;
        self.overlay = None;
        self.dirty = true;
    }

    fn handle(&mut self, event: Event) {
        match &event {
            Event::Focus(false) | Event::MouseMove { .. } | Event::MouseLeave | Event::MouseDown { .. }
                | Event::Wheel { .. } | Event::PreciseWheel { .. } => self.hide_pointer(false),
            Event::Char(c) | Event::AltChar(c) if !c.is_control() => self.hide_pointer(true),
            Event::Key { key: Key::Backspace | Key::Delete | Key::Enter, pressed: true, .. } => self.hide_pointer(true),
            Event::Preedit(p) if !p.is_empty() => self.hide_pointer(true),
            _ => {}
        }
        if matches!(event, Event::MouseDown { .. } | Event::Key { pressed: true, .. } | Event::Char(_) | Event::Focus(false)) {
            self.primary.cancel_request();
        }
        if matches!(event, Event::Focus(false)) { self.primary.reset_field(); self.undo_pressed = false; }
        if self.route_pointer(&event) {
            if matches!(event, Event::MouseDown { .. } | Event::Wheel { .. } | Event::PreciseWheel { .. }) { self.modifier_gesture.cancel(); }
            return;
        }
        if self.rewind.is_some() && self.close_confirm.is_none() && self.vault_prompt.is_none() && self.rewind_event(&event) { return; }
        if let Event::Key { key, mods, pressed } = &event {
            self.protocol_chars = 0;
            if !pressed { self.protocol_release(*key, *mods); }
            else if !self.key_details.repeat { self.reported_keys.remove(&(*key, self.key_details.functional)); }
        }
        if self.vault_prompt.is_some() && self.vault_prompt_event(&event) {
            if matches!(event, Event::Key { key: Key::Escape | Key::Enter, pressed: true, .. }) {
                self.swallow_control = true;
            }
            return;
        }
        if self.overview.is_some() && self.close_confirm.is_none() && self.vault_prompt.is_none() && self.overview_event(&event) { return; }
        if self.paste_editor_event(&event) { return; }
        if self.ssh_forward_form_event(&event) {
            if self.ssh_forward_form.is_none() {
                self.swallow_control = matches!(event, Event::Key { key: Key::Enter | Key::Escape, pressed: true, .. });
                self.swallow_char = matches!(event, Event::Key { key: Key::Space, pressed: true, .. });
            }
            return;
        }
        match event {
            Event::Accessibility(action) => self.perform_accessibility(action),
            Event::AccessibilityRefresh => self.dirty = true,
            Event::Resized { width, height } => {
                self.resizing |= self.last_frame.is_some() && self.size != (width as f32, height as f32);
                self.size = (width as f32, height as f32);
                self.dirty = true;
            }
            Event::ScaleChanged(s) => {
                self.scale = s;
                self.dirty = true;
            }
            Event::Key { key: Key::Control, mods, pressed: false } if !mods.ctrl => self.finish_mru(),
            Event::Key { key, mods, pressed: true } if key.is_modifier() => {
                if self.key_table.is_none() && self.protocol_focus() && !self.keymap.is_pending() { self.protocol_press(key, mods, self.mode()); }
            }
            Event::NativeKey { .. } => unreachable!(),
            Event::Key { key, .. } if key.is_modifier() => {}
            Event::Key { key, mods, pressed: true } => {
                self.modifier_gesture.cancel();
                self.on_key(key, mods);
            }
            Event::Key { .. } => {}
            Event::Char(c) => {
                self.modifier_gesture.cancel();
                self.on_char(c, false);
            }
            Event::AltChar(c) => {
                self.modifier_gesture.cancel();
                self.on_char(c, true);
            }
            Event::PrimaryPasted { request, text } => self.finish_primary_paste(request, text),
            Event::Pasted(t) => self.paste(t),
            Event::ClipboardText { request, text } => self.clipboard_text(request, text),
            Event::VaultPasted { input, text } => self.paste_vault(input, text),
            Event::ProgramClipboard { pane, generation, selection, bell, text } => self.finish_program_read(pane, generation, selection, bell, text),
            Event::DebugOutputPasted { pane, text } => self.paste_debug_output(pane, &text),
            Event::PasteEditorText { request, text } => self.editor_clipboard(request, text),
            Event::DebugFixturePasted(text) => self.load_debug_output(crate::debug_output::Source::Fixture(text)),
            Event::ConfigEditorPasted { request, text } => self.paste_config_editor(request, &text),
            Event::Preedit(p) => {
                self.preedit = if self.settings.as_ref().is_some_and(|page| page.editing_passphrase()) { Preedit::default() } else { p };
                self.dirty = true;
            }
            Event::Focus(f) => {
                if !f {
                    self.reported_keys.clear();
                    self.cancel_quick_selection();
                    self.mru.cancel();
                    if matches!(self.drag, Drag::Select { .. } | Drag::Pointer(_, _)) { self.drag = Drag::None; }
                    self.dirty = true;
                }
                self.focused = f;
                self.update_announcer(self.clock());
                self.mouse_mods = Mods::NONE;
                self.modifier_gesture = Default::default();
                self.reset_shortcut();
                self.reset_blink();
                for p in self.panes.values() {
                    p.terminal.lock().set_focus(f);
                }
                if self.mode().contains(TermMode::FOCUS_IN_OUT) {
                    self.effects.push(Effect::Write { pane: self.focused_pane().unwrap_or(0), origin: None, bytes: if f { b"\x1b[I".to_vec() } else { b"\x1b[O".to_vec() } });
                }
            }
            Event::ThemeChanged { dark } => {
                self.system_dark = dark;
                self.restyle();
            }
            Event::Animations(on) => self.set_system_animations(on),
            Event::MouseMove { x, y } => self.on_move(x, y),
            Event::MouseDown { x, y, button, clicks } => {
                if self.mru.selection().is_some() {
                    self.mru.cancel();
                    self.dirty = true;
                }
                self.modifier_gesture.cancel();
                self.on_down(x, y, button, clicks);
            }
            Event::MouseUp { x, y, button } => self.on_up(x, y, button),
            Event::Modifiers(mods) => {
                if !mods.ctrl {
                    self.finish_mru();
                }
                let update_link = self.link_modifier_held(self.mouse_mods) != self.link_modifier_held(mods);
                self.dirty |= self.mouse_mods.ctrl != mods.ctrl && self.hovered_secret(self.mouse, true).is_some();
                self.mouse_mods = mods;
                if update_link && self.drag == Drag::None && self.terminal_has_focus() {
                    let (x, y) = self.mouse;
                    if self.update_hover_link(x, y) {
                        self.set_cursor(if self.hover_link.is_some() { CursorIcon::Hand } else { CursorIcon::Default });
                    }
                }
                if let Some(mods) = self.modifier_gesture.change(mods) {
                    let chord = Chord { key: Key::ModifiersOnly, mods };
                    if !self.capture_shortcut(chord) {
                        self.non_keyboard_shortcut(chord);
                    }
                }
            }
            Event::Wheel { dx, dy } => {
                self.modifier_gesture.cancel();
                self.on_wheel(dx, dy, None);
            }
            Event::PreciseWheel { dx, dy, pixels_per_notch } => {
                self.modifier_gesture.cancel();
                if pixels_per_notch.is_finite() && pixels_per_notch > 0.0 {
                    self.on_wheel(dx / pixels_per_notch, dy / pixels_per_notch, Some(dy));
                }
            }
            Event::MouseLeave => {
                self.mouse = (-1.0, -1.0);
                self.hover = HitArea::Client;
                if self.menu.is_some() {
                    self.menu_hover(self.mouse.0, self.mouse.1);
                }
                self.dirty = true;
            }
            Event::DroppedFiles(paths) if self.colors_page_open() => self.request_scheme_import(paths),
            Event::FilesDropped { paths, .. } if self.colors_page_open() => {
                self.file_drag_leave();
                self.request_scheme_import(paths);
            }
            Event::DroppedFiles(paths) => {
                if self.quick_selection.is_some() || self.overlay.as_ref().is_some_and(|o| o.kind.has_detail_rows()) || self.global_transfers_open() {
                    return;
                }
                if self.offered_pane().is_some() {
                    if let Some(pane) = self.awaiting_pane() {
                        if self.input_blocked(pane) { return; }
                        self.effects.push(Effect::SendFiles { pane, files: paths.into_iter().map(std::path::PathBuf::from).collect() });
                    }
                } else if self.files.is_some() {
                    self.files_dropped(paths);
                } else if let Some(pane) = self.focused_pane() {
                    self.insert_dropped_paths(pane, &paths);
                }
            }
            Event::FileDragOver { x, y, count } => self.file_drag_over(x, y, count),
            Event::FileDragLeave => self.file_drag_leave(),
            Event::FilesDropped { x, y, paths } => self.files_dropped_at(x, y, paths),
            Event::CloseRequested => self.request_close(crate::close::CloseTarget::Window),
            Event::SessionEnding => {
                self.close_all();
                self.effects.push(Effect::Close);
            }
            Event::Timer => self.on_timer(),
            Event::GlobalHotkey => {}
            Event::NotificationEnded(target, reason) => self.notification_ended(target, reason),
            Event::NotificationClicked(tab) => self.notification_clicked(tab),
        }
    }

    fn on_key(&mut self, key: Key, mods: Mods) {
        if key == Key::Escape && self.protocol_focus() && self.running_macro.as_ref().is_some_and(|run| run.pane == self.focused_pane()) {
            self.swallow_control = true;
            return self.stop_macro(crate::i18n::t("Macro cancelled"));
        }
        if self.key_table.is_some() && self.protocol_focus() && self.table_key(key, mods) {
            self.protocol_chars = self.key_details.text.chars().count().max(1);
            return;
        }
        if self.quick_selection.is_some() {
            self.swallow_char = false;
            self.swallow_chord = None;
            self.swallow_control = true;
            if key == Key::Escape {
                self.cancel_quick_selection();
            }
            return;
        }
        if self.copy_mode_key(key, mods) {
            return;
        }
        let ssh_auth = self.ssh_auth_active();
        let modal = self.overlay.is_some() || self.paste_confirm.is_some() || self.close_confirm.is_some() || self.menu.is_some() || self.rename.is_some() || self.pane_rename.is_some() || self.settings.is_some() || self.files.is_some() || self.global_transfers_open() || self.sidebar_focused() || self.rearranging() || ssh_auth;
        self.swallow_char = false;
        self.swallow_chord = None;
        self.swallow_control = (modal || self.tabs.is_empty()) && matches!(key, Key::Enter | Key::Escape | Key::Tab | Key::Backspace);
        if !modal && !mods.any() && self.protocol_focus() && matches!(key, Key::Enter | Key::Escape) && self.focused_pane().is_some_and(|id| self.correction_key(id, key)) {
            self.swallow_control = true;
            return;
        }
        if crate::chord_hint::cancels(key, self.keymap.is_pending()) {
            self.reset_shortcut();
            self.swallow_chord = Some(key);
            return;
        }
        if self.mru.selection().is_some() {
            if key == Key::Escape {
                self.mru.cancel();
                self.swallow_char = true;
                self.dirty = true;
            } else if key != Key::Other {
                if let Outcome::Action(action @ (Action::NextMruTab | Action::PreviousMruTab)) = self.keymap.press(Chord { key, mods }) {
                    self.switch_mru(action, mods.ctrl);
                }
                self.swallow_chord = Some(key);
            }
            return;
        }
        if !modal && key == Key::Escape && self.focused_pane().and_then(|id| self.panes.get_mut(&id)).and_then(|p| p.paste_progress.pop_front()).is_some() {
            self.swallow_control = true;
            self.dirty = true;
            return;
        }
        if !modal && self.search.is_none() && self.cancel_focused_reconnect() {
            self.swallow_char = true;
            self.reset_shortcut();
            return;
        }
        if self.primary_field_key(key, mods) { return; }
        if self.overlay.is_some() {
            self.overlay_key(key, mods);
            return;
        }
        if self.close_confirm.is_some() {
            return self.close_key(key);
        }
        if self.paste_confirm.is_some() {
            return self.paste_key(key);
        }
        if self.menu.is_some() {
            return self.menu_key(key);
        }
        if self.rename.is_some() {
            return self.rename_key(key, mods);
        }
        if self.pane_rename.is_some() {
            return self.pane_rename_key(key, mods);
        }
        if self.global_transfers_open() {
            return match self.keymap.press(Chord { key, mods }) {
                Outcome::Action(Action::SftpTransfers) => self.toggle_global_transfers(),
                Outcome::Action(action @ (Action::Tab(_) | Action::NextTab | Action::PreviousTab | Action::NextMruTab | Action::PreviousMruTab | Action::ToggleLastTab | Action::NewTab)) => self.run(action),
                _ => self.global_transfers_key(key),
            };
        }
        if self.files.is_some() {
            match self.keymap.press(Chord { key, mods }) {
                Outcome::Action(Action::OpenFiles) => return self.close_files(),
                Outcome::Action(Action::SftpTransfers) => return self.toggle_global_transfers(),
                _ => {}
            }
            return self.files_key(key, mods);
        }
        if !modal {
            if let Some(pane) = self.offered_pane() {
                self.swallow_control = true;
                return self.offer_key(pane, key, mods);
            }
        }
        if let Some(page) = self.settings.as_ref() {
            if page.capture.is_some() {
                self.swallow_char = true;
                return self.settings_key(key, mods);
            }
            if page.editing_passphrase() || page.editor.is_some() || page.group_editor.is_some() || page.scheme_editor.is_some() || page.deleting_scheme.is_some() {
                return self.settings_key(key, mods);
            }
            let editing = page.editing() || page.extensions.editing || self.config_editor_focused();
            if !editing && page.current_shortcut().is_some() && crate::settings::shortcut_edit_key(key, mods) {
                self.reset_shortcut();
                return self.settings_key(key, mods);
            }
            match self.keymap.press(Chord { key, mods }) {
                Outcome::Action(Action::Settings) => return self.close_settings(),
                Outcome::Action(a) if !editing && a.works_beside_settings() => {
                    self.swallow_chord = Some(key);
                    return self.run_shortcut(a, mods);
                }
                _ => {}
            }
            return self.settings_key(key, mods);
        }
        if !modal && mods.ctrl && mods.alt && !mods.shift && !mods.meta && matches!(key, Key::Up | Key::Down)
            && self.stack_arrow(key, mods) { return; }
        if self.protocol_focus() && self.hook_preview_key(key, mods) { return; }
        if self.protocol_focus() && self.git_view_key(key, mods) { return; }
        if self.protocol_focus() && self.viewer_key(key, mods) { return; }
        if self.sidebar_key(key, mods) {
            return;
        }
        if self.rearrange_key(key, mods) {
            self.swallow_chord = Some(key);
            return;
        }
        if ssh_auth {
            if mods.ctrl && !matches!(key, Key::Char('C' | 'V')) {
                if let Outcome::Action(action) = self.keymap.press(Chord { key, mods }) {
                    if action.works_beside_settings() {
                        self.swallow_chord = Some(key);
                        return self.run_shortcut(action, mods);
                    }
                }
            }
            return self.ssh_auth_key(key, mods);
        }
        if key == Key::Other && ((self.key_details.functional.is_none() && self.key_details.unmodified.is_none()) || !self.mode().intersects(TermMode::KITTY_KEYBOARD_PROTOCOL)) {
            return;
        }
        if !self.keymap.is_pending() && self.search_key(key, mods) {
            return;
        }
        if self.search.is_none() && !self.keymap.is_pending() && !mods.ctrl && !mods.alt && !mods.meta && (!mods.shift || key == Key::Char('S')) && self.task_key(key) {
            self.swallow_control = true;
            self.swallow_chord = Some(key);
            return;
        }
        let outcome = self.press_chord(Chord { key, mods });
        if outcome != Outcome::Action(Action::FillPassword) && key != Key::Other {
            self.dismiss_offer();
        }
        match outcome {
            Outcome::Action(a) => {
                self.swallow_chord = Some(key);
                self.run_shortcut(a, mods);
            }
            Outcome::Pending => self.swallow_chord = Some(key),
            Outcome::None if self.search.is_some() => { self.search_key(key, mods); }
            Outcome::None if self.sidebar_focused() => {}
            Outcome::None if self.rearranging() => {}
            Outcome::None if self.tabs.is_empty() => {
                if mods == Mods::NONE {
                    self.start_key(key);
                }
            }
            Outcome::None => {
                let mode = self.mode();
                if self.protocol_press(key, mods, mode) { return; }
                if let Some(e) = encode_key(key, mods, mode) {
                    self.swallow_char = e.swallows_char;
                    self.write_focused(e.bytes);
                }
            }
        }
    }

    pub(crate) fn run_shortcut(&mut self, action: Action, mods: Mods) {
        if mods.ctrl && matches!(action, Action::NextMruTab | Action::PreviousMruTab) {
            self.switch_mru(action, true);
        } else {
            self.run(action);
        }
    }

    fn protocol_focus(&self) -> bool {
        self.terminal_has_focus() && self.search.is_none() && self.copy_mode.is_none_or(|mode| Some(mode.pane) != self.focused_pane()) && self.vault_prompt.is_none()
            && self.offered_pane().is_none() && !self.ssh_auth_active() && self.mru.selection().is_none()
    }

    fn protocol_press(&mut self, key: Key, mods: Mods, mode: TermMode) -> bool {
        let encoded = crate::keyboard_protocol::encode(key, mods, mode, &self.key_details, false);
        let text_key = matches!(key, Key::Char(_) | Key::Other | Key::Space) && !self.key_details.text.is_empty();
        if encoded.is_none() && !text_key { return false; }
        if let Some(pane) = self.focused_pane().filter(|_| mode.contains(TermMode::REPORT_EVENT_TYPES)) {
            self.reported_keys.insert((key, self.key_details.functional), pane);
        }
        let Some(encoded) = encoded else { return false };
        self.protocol_chars = if encoded.swallows_char { self.key_details.text.chars().count().max(1) } else { 0 };
        self.swallow_char = false;
        self.write_focused(encoded.bytes);
        true
    }

    fn protocol_release(&mut self, key: Key, mods: Mods) {
        let Some(pane) = self.reported_keys.remove(&(key, self.key_details.functional)) else { return };
        if self.focused_pane() != Some(pane) || !self.protocol_focus() { return; }
        if let Some(encoded) = crate::keyboard_protocol::encode(key, mods, self.mode(), &self.key_details, true) {
            self.write_focused(encoded.bytes);
        }
    }

    fn on_char(&mut self, c: char, alt: bool) {
        if self.key_table.is_some() && self.protocol_focus() {
            self.expire_table(self.clock());
            if self.key_table.is_some() { return; }
        }
        if self.protocol_chars > 0 {
            self.protocol_chars -= 1;
            return;
        }
        if self.mru.selection().is_some() {
            return;
        }
        if std::mem::take(&mut self.swallow_char) {
            return;
        }
        if let Some(key) = self.swallow_chord.take() {
            if c.is_control() || matches!(key, Key::Char(k) if k.eq_ignore_ascii_case(&c)) {
                return;
            }
        }
        if std::mem::take(&mut self.swallow_control) && c.is_control() {
            return;
        }
        if self.quick_selection.is_some() {
            if !alt && c.is_ascii_alphabetic() {
                self.quick_selection_char(c);
            }
            return;
        }
        if !alt && self.copy_mode_char(c) {
            return;
        }
        if self.primary.editing() && !c.is_control() && self.replace_field_selection(&c.to_string()) { return; }
        if let Some(o) = self.overlay.as_mut() {
            if !c.is_control() {
                o.insert(&c.to_string());
                self.dirty = true;
            }
            self.session_search_edited();
            self.preview_scheme();
            return;
        }
        if self.menu.is_some() || self.paste_confirm.is_some() || self.close_confirm.is_some() {
            return;
        }
        if self.rename.is_some() {
            return self.rename_text(&c.to_string());
        }
        if self.pane_rename.is_some() {
            return self.pane_rename_text(&c.to_string());
        }
        if self.global_transfers_open() {
            return;
        }
        if self.files.is_some() {
            return self.files_text(&c.to_string());
        }
        if self.settings.is_some() {
            return self.settings_text(&c.to_string());
        }
        if self.sidebar_focused() {
            return self.sidebar_text(&c.to_string());
        }
        if self.rearranging() {
            return self.rearrange_char(c);
        }
        if self.ssh_auth_active() && self.ssh_auth_text(&c.to_string()) { return; }
        if let Some(pane) = self.offered_pane() {
            if !c.is_control() {
                if let Some((PaneTransfer::AwaitingFiles | PaneTransfer::DebugPath { .. }, p)) = self.offers.get_mut(&pane) {
                    p.push(c);
                }
                self.dirty = true;
            }
            return;
        }
        if self.search.is_some() {
            if !alt {
                self.search_char(c);
            }
            return;
        }
        if self.cancel_focused_reconnect() {
            return;
        }
        if self.focused_pane().and_then(|id| self.panes.get(&id)).is_some_and(|p| p.task_paused) { return; }
        let bytes = if alt && self.config.terminal.alt_is_meta {
            encode_alt_char(c)
        } else {
            let mut buf = [0u8; 4];
            c.encode_utf8(&mut buf).as_bytes().to_vec()
        };
        self.write_focused(bytes);
    }

    pub(crate) fn pane_at(&self, x: f32, y: f32) -> Option<(PaneId, Rect)> {
        self.layout.panes.iter().rev().find(|(_, r)| r.contains(x, y)).copied()
    }

    fn terminal_scrollbar_track(&self, rect: Rect) -> Rect {
        let s = self.ui();
        let inset = (2.0 * s).round();
        let width = (10.0 * s).round().min((rect.w - inset).max(0.0));
        let track = rect.inset(0.0, (4.0 * s).round());
        Rect::new(track.right() - inset - width, track.y, width, track.h)
    }

    pub(crate) fn terminal_scrollbar(&self, rect: Rect, terminal: &Terminal) -> Option<Scrollbar> {
        let s = self.ui();
        let track = self.terminal_scrollbar_track(rect);
        let width = (4.0 * s).round();
        if track.w < width { return None; }
        Scrollbar::for_viewport(track, width, (24.0 * s).round(), terminal.size().rows as f32, terminal.history() as f32)
    }

    fn terminal_scrollbar_at(&self, x: f32, y: f32) -> Option<(PaneId, Scrollbar, f32)> {
        let (pane, rect) = self.pane_at(x, y)?;
        let rect = self.pane_terminal_rect(pane, rect);
        if !self.terminal_scrollbar_track(rect).contains(x, y)
            || self.search.as_ref().is_some_and(|bar| bar.pane == pane && bar.count > 0 && !bar.error)
        {
            return None;
        }
        let terminal = self.panes.get(&pane)?.terminal.lock();
        let bar = self.terminal_scrollbar(rect, &terminal)?;
        let scroll = terminal.history().saturating_sub(terminal.display_offset()) as f32;
        Some((pane, bar, scroll))
    }

    fn start_terminal_scrollbar_drag(&mut self, x: f32, y: f32) -> bool {
        let Some((pane, bar, scroll)) = self.terminal_scrollbar_at(x, y) else { return false };
        let thumb = bar.thumb(scroll);
        let in_thumb = (thumb.y..thumb.bottom()).contains(&y);
        let grab = if in_thumb { y - bar.thumb_top(scroll) } else { thumb.h / 2.0 };
        self.drag = Drag::TerminalScrollbar { pane, grab };
        self.hover_link = None;
        self.dirty = true;
        if !in_thumb { self.drag_terminal_scrollbar(pane, grab, y); }
        true
    }

    fn drag_terminal_scrollbar(&mut self, pane: PaneId, grab: f32, y: f32) {
        let Some((_, rect)) = self.layout.panes.iter().find(|(id, _)| *id == pane) else { return };
        let Some(state) = self.panes.get(&pane) else { return };
        let mut terminal = state.terminal.lock();
        let Some(bar) = self.terminal_scrollbar(self.pane_terminal_rect(pane, *rect), &terminal) else { return };
        let next = terminal.history().saturating_sub(bar.scroll_at(y, grab).round() as usize);
        let current = terminal.display_offset();
        if next != current {
            terminal.scroll(Scroll::Delta(next as i32 - current as i32));
            self.dirty = true;
        }
    }

    pub(crate) fn cell_at(&self, pane: PaneId, rect: Rect, x: f32, y: f32) -> (usize, usize, aster_vt::Side) {
        let Some(m) = self.metrics else { return (0, 0, aster_vt::Side::Left) };
        let inner = view::pane_inner_with(self.pane_terminal_rect(pane, rect), self.ui(), &self.config.terminal);
        let size = self.panes.get(&pane).map(|p| p.size).unwrap_or(Size::new(1, 1));
        let fx = ((x - inner.x) / m.w).max(0.0);
        let col = (fx as usize).min(size.cols - 1);
        let line = (((y - inner.y) / m.h).max(0.0) as usize).min(size.rows - 1);
        let side = if fx.fract() < 0.5 { aster_vt::Side::Left } else { aster_vt::Side::Right };
        (line, col, side)
    }

    fn report(&mut self, pane: PaneId, rect: Rect, action: MouseAction, x: f32, y: f32, mods: Mods) -> bool {
        let Some(p) = self.panes.get(&pane) else { return false };
        let mode = p.terminal.lock().mode();
        if !mode.intersects(TermMode::MOUSE_MODE) || (matches!(action, MouseAction::Motion(None)) && self.pane_header(pane, rect).contains(x, y)) {
            return false;
        }
        let (line, col, _) = self.cell_at(pane, rect, x, y);
        if let Some(bytes) = encode_mouse(action, col, line, mods, mode) {
            self.effects.push(Effect::Write { pane, origin: None, bytes });
        }
        true
    }

    fn hide_pointer(&mut self, hide: bool) {
        let hidden = hide && self.config.mouse.hide_while_typing && self.focused && self.drag == Drag::None;
        if hidden != self.pointer_hidden {
            self.pointer_hidden = hidden;
            self.effects.push(Effect::Cursor(if hidden { CursorIcon::Hidden } else { self.cursor_icon }));
        }
    }

    pub(crate) fn set_cursor(&mut self, c: CursorIcon) {
        if self.cursor_icon != c {
            self.cursor_icon = c;
            if !self.pointer_hidden { self.effects.push(Effect::Cursor(c)); }
        }
    }

    pub(crate) fn splitter_at(&self, x: f32, y: f32) -> Option<&crate::panes::Splitter> {
        if self.focused_pane().is_some_and(|p| self.multiplexers.routes.contains_key(&p)) { return None; }
        let grab = (3.0 * self.ui()).max(3.0);
        self.layout.splitters.iter().find(|s| s.rect.inset(-grab, -grab).contains(x, y))
    }

    fn on_move(&mut self, x: f32, y: f32) {
        if self.primary_field_move(x) { self.mouse = (x, y); return; }
        let previous = self.mouse;
        let was_on_bar = self.chrome.tab_bar.contains(self.mouse.0, self.mouse.1);
        let was_on_sidebar = self.chrome.profile_sidebar.contains(self.mouse.0, self.mouse.1);
        self.mouse = (x, y);
        if !self.pending_closes.is_empty() && self.drag == Drag::None {
            let hit = self.undo_hit(x, y);
            self.dirty |= hit != self.undo_hit(previous.0, previous.1);
            if hit || self.undo_pressed {
                self.hover_link = None;
                self.set_cursor(if hit { CursorIcon::Hand } else { CursorIcon::Default });
                return;
            }
        }
        self.dirty |= self.task_rerun_at(previous.0, previous.1) != self.task_rerun_at(x, y);
        self.dirty |= self.overlay.is_some() && previous != self.mouse;
        if self.config_editor_mouse_move(x, y) { return; }
        if self.drag == Drag::None && self.update_hovered(x, y) {
            self.hover = HitArea::Client;
            self.hover_link = None;
            self.set_cursor(CursorIcon::Default);
            self.dirty = true;
            return;
        }
        let hover = self.hit_test(x, y);
        if hover != self.hover {
            self.hover = hover;
            self.dirty = true;
        }
        if was_on_bar || was_on_sidebar || self.chrome.tab_bar.contains(x, y) {
            self.dirty = true;
        }
        match self.drag.clone() {
            Drag::Pointer(press, action) => return self.drag_binding(press, action, x, y),
            Drag::SnippetResize => {
                let w = crate::profile_sidebar::width((self.chrome.snippets.right() - x) / self.ui());
                if let Some(p) = self.snippet_panel.as_mut() { p.width = w; }
                self.set_cursor(CursorIcon::ResizeHorizontal);
                self.dirty = true;
                return;
            }
            Drag::SidebarResize { .. } => return self.resize_sidebar(x),
            Drag::Pane { pane, start, moved } => return self.drag_pane(pane, start, moved, x, y),
            Drag::SettingsScrollbar { page, grab } => return self.drag_settings_scrollbar(page, grab, y),
            Drag::TerminalScrollbar { pane, grab } => return self.drag_terminal_scrollbar(pane, grab, y),
            Drag::Select { pane, prompt_click, .. } => {
                if prompt_click.is_some_and(|(sx, sy)| (sx-x).abs().max((sy-y).abs()) >= 3.0*self.ui()) {
                    if let Drag::Select { prompt_click, .. } = &mut self.drag { *prompt_click = None; }
                }
                self.set_cursor(CursorIcon::Default);
                return self.move_selection(pane, x, y);
            }
            Drag::Report { pane, button } => {
                if let Some(rect) = self.layout.panes.iter().find(|(id, _)| *id == pane).map(|(_, r)| *r) {
                    self.report(pane, rect, MouseAction::Motion(Some(button)), x, y, Mods::NONE);
                }
                return;
            }
            Drag::Splitter { path, axis, span } => {
                let ratio = match axis {
                    Axis::Horizontal => (x - span.x) / span.w.max(1.0),
                    Axis::Vertical => (y - span.y) / span.h.max(1.0),
                };
                if let Some(tab) = self.tabs.get_mut(self.active) {
                    tab.root.set_ratio(&path, ratio);
                    self.resizing = true;
                }
                self.dirty = true;
                return;
            }
            Drag::Tab { index, start, grab, moved } => return self.drag_tab(index, start, grab, moved, x, y),
            _ => {}
        }
        if self.sidebar_move(x, y) {
            self.hover_link = None;
            return;
        }
        if self.tabs.is_empty() && self.overlay.is_none() && self.chrome.content.contains(x, y) {
            let hit = self.start_page().hit(x, y);
            self.set_cursor(if hit.is_some() { CursorIcon::Hand } else { CursorIcon::Default });
            self.dirty = true;
            return;
        }
        if self.settings.is_some() || self.files.is_some() {
            self.dirty |= self.chrome.content.contains(previous.0, previous.1);
            if self.chrome.content.contains(x, y) {
                self.dirty = true;
                self.hover_link = None;
                self.set_cursor(CursorIcon::Default);
                return;
            }
        }
        let modal = self.overlay.is_some() || self.paste_confirm.is_some() || self.close_confirm.is_some() || self.rename.is_some() || self.pane_rename.is_some() || self.sidebar_focused() || self.rearranging();
        if self.config.panes.focus_follows_mouse && !modal && self.drag == Drag::None {
            if let Some((pane, _)) = self.pane_at(x, y) {
                self.focus_pane(pane);
            }
        }
        if !modal && self.drag == Drag::None {
            if self.search_ruler_rect().is_some_and(|rect| rect.contains(x, y)) {
                self.hover_link = None;
                self.set_cursor(CursorIcon::Hand);
                self.dirty = true;
                return;
            }
            if let Some(cursor) = self.pane_at(x, y).and_then(|(pane, rect)| self.ssh_pointer_at(pane, rect, x, y)) {
                self.hover_link = None;
                self.set_cursor(cursor);
                self.dirty = true;
                return;
            }
            if self.pane_at(previous.0, previous.1).and_then(|(pane, rect)| self.ssh_pointer_at(pane, rect, previous.0, previous.1)).is_some() {
                self.dirty = true;
            }
            if self.terminal_scrollbar_at(x, y).is_some() {
                self.hover_link = None;
                self.set_cursor(CursorIcon::Hand);
                self.dirty = true;
                return;
            }
            self.dirty |= self.terminal_scrollbar_at(previous.0, previous.1).is_some();
        }
        self.update_hover_link(x, y);
        if self.mouse_mods.ctrl {
            self.dirty |= self.hovered_secret(previous, true) != self.hovered_secret(self.mouse, true);
        }
        let icon = if self.pane_header_at(x, y).is_some() {
            if self.pane_rename.is_some() { CursorIcon::Text } else { CursorIcon::Hand }
        } else if let Some(s) = self.splitter_at(x, y) {
            if s.axis == Axis::Horizontal {
                CursorIcon::ResizeHorizontal
            } else {
                CursorIcon::ResizeVertical
            }
        } else if self.hover_link.is_some() {
            CursorIcon::Hand
        } else {
            CursorIcon::Default
        };
        self.set_cursor(icon);
        if let Some((pane, rect)) = self.pane_at(x, y) {
            self.report(pane, rect, MouseAction::Motion(None), x, y, Mods::NONE);
        }
    }

    fn update_hover_link(&mut self, x: f32, y: f32) -> bool {
        let link = if self.link_modifier_held(self.mouse_mods) { self.link_at(x, y) } else { None };
        if self.hover_link == link { return false; }
        self.hover_link = link;
        self.dirty = true;
        true
    }

    pub(crate) fn link_modifier_held(&self, held: Mods) -> bool {
        match self.config.terminal.link_modifier {
            LinkModifier::None => true,
            LinkModifier::Ctrl => held.ctrl,
            LinkModifier::Shift => held.shift,
        }
    }

    pub(crate) fn use_link(&mut self, link: HoverLink, copy: bool) {
        if copy {
            self.push(Effect::SetClipboard(self.redact_output(link.target)));
        } else if link.target.chars().any(char::is_control) {
            self.output_path_failed();
        } else if crate::quick_selection::is_url(&link.target) {
            self.push(Effect::Open(link.target));
        } else if !link.explicit || link.target.get(..7).is_some_and(|s| s.eq_ignore_ascii_case("file://")) {
            if let Some(effect) = self.open_output_path(link.pane, link.target.clone()) { self.push(effect); }
            else if !link.explicit { self.push(Effect::Open(open_target(&link.target))); }
            else { self.output_path_failed(); }
        } else { self.output_path_failed(); }
    }

    pub(crate) fn link_at(&mut self, x: f32, y: f32) -> Option<HoverLink> {
        if self.pointer_owner() != crate::pointer::Owner::Base || !matches!(self.drag, Drag::None) {
            return None;
        }
        let (pane, rect) = self.pane_at(x, y)?;
        if self.pane_header(pane, rect).contains(x, y) {
            return None;
        }
        let (line, col, _) = self.cell_at(pane, rect, x, y);
        let p = self.panes.get(&pane)?;
        self.link_cache.link(pane, &p.terminal, p.profile.is_local() && !p.profile.is_wsl(), line, col)
    }

    fn click_count(&mut self, x: f32, y: f32, clicks: u8, button: MouseButton) -> u8 {
        let now = Instant::now();
        let near = |px: f32, py: f32| (px - x).abs() < 4.0 * self.scale && (py - y).abs() < 4.0 * self.scale;
        let n = match self.last_click {
            Some((t, px, py, n, b)) if b == button && now.duration_since(t) < Duration::from_millis(500) && near(px, py) && clicks >= 2 => (n + 1).clamp(2, 3),
            Some((t, px, py, n, b)) if b == button && now.duration_since(t) < Duration::from_millis(500) && near(px, py) && n >= 2 => 3,
            _ => clicks.max(1),
        };
        self.last_click = Some((now, x, y, n, button));
        n
    }

    fn on_down(&mut self, x: f32, y: f32, button: MouseButton, clicks: u8) {
        self.mouse = (x, y);
        if let Some((_, rects)) = self.crash_geometry().filter(|(r, _)| r.contains(x, y)) {
            if button == MouseButton::Left {
                if let Some(i) = rects.iter().position(|r| r.contains(x, y)) { self.choose_crash_action(crate::crash_notice::buttons()[i].1); }
            }
            return;
        }
        self.dirty = true;
        if let Some((_, undo)) = self.undo_toast_rect(self.clock()).filter(|(r, _)| r.contains(x, y)) {
            self.undo_pressed = button == MouseButton::Left && undo.contains(x, y);
            return;
        }
        if self.quick_selection.is_some() {
            self.cancel_quick_selection();
            return;
        }
        let chord = Chord { key: Key::Mouse(button), mods: self.mouse_mods };
        if self.capture_shortcut(chord) {
            return;
        }
        if self.primary_field_down(x, y, button, clicks) { return; }
        if button == MouseButton::Left {
            let target = self.layout.panes.iter().find(|(id, rect)| {
                self.panes.get(id).is_some_and(|p| !p.paste_progress.is_empty()) && crate::paste_editor::progress_rect(*rect, self.ui()).1.contains(x, y)
            }).map(|(id, _)| *id);
            if let Some(id) = target { self.panes.get_mut(&id).unwrap().paste_progress.pop_front(); return; }
        }
        if button == MouseButton::Left && self.accept_workspace_offer(x, y) { return; }
        if button == MouseButton::Left && self.layout.panes.iter().any(|(id, r)| self.layout.headers.contains(id) && r.contains(x, y)) {
            if let Some((id, _)) = self.layout.panes.iter().find(|(_, r)| r.contains(x, y)) { self.focus_pane(*id); }
            return;
        }
        if self.update_click(x, y) {
            return;
        }
        if let Some(r) = self.rename.as_ref() {
            let inside = self.chrome.tabs.get(r.tab).is_some_and(|t| t.rect.contains(x, y));
            if !inside {
                self.commit_rename();
            } else if button == MouseButton::Left {
                return;
            }
        }
        if let Some(edit) = &self.pane_rename {
            if self.pane_header_at(x, y) == Some(edit.pane) && button == MouseButton::Left {
                return;
            }
            self.commit_pane_rename();
        }
        if self.sidebar_down(x, y, button, clicks) {
            return;
        }
        if self.files.is_some() && self.chrome.content.contains(x, y) {
            if button == MouseButton::Left {
                let n = self.click_count(x, y, clicks, button);
                self.files_click(x, y, n);
            } else if button == MouseButton::Right {
                self.files_context_menu(x, y);
            }
            return;
        }
        if self.settings.is_some() && self.chrome.content.contains(x, y) {
            if button == MouseButton::Right && self.open_profile_visibility_menu(x, y) { return; }
            if button == MouseButton::Middle && self.primary.enabled && self.config_editor_primary_click(x, y) { return; }
            if button == MouseButton::Left {
                self.settings_click(x, y);
            } else {
                self.non_keyboard_shortcut(chord);
            }
            return;
        }
        if self.tabs.is_empty() && self.chrome.content.contains(x, y) {
            if button == MouseButton::Left {
                let page = self.start_page();
                if let Some(i) = page.hit(x, y) {
                    self.start_selected = i;
                    self.launch_start_entry(page.entries[i]);
                }
            } else {
                self.non_keyboard_shortcut(chord);
            }
            return;
        }
        if button == MouseButton::Left && self.search_click(x, y) {
            return;
        }
        let hit = self.hit_test(x, y);
        if matches!(hit, HitArea::Minimize | HitArea::Maximize | HitArea::Close) {
            self.drag = Drag::Button(hit);
            return;
        }
        if !self.tab_bar_hidden() && self.chrome.tab_bar.contains(x, y) {
            if self.chrome.settings.contains(x, y) {
                if button == MouseButton::Left {
                    self.drag = Drag::SettingsButton;
                }
                return;
            }
            if self.chrome.tab_menu.contains(x, y) {
                if button == MouseButton::Left {
                    self.drag = Drag::TabProfiles;
                }
                return;
            }
            if self.chrome.more.contains(x, y) {
                if button == MouseButton::Left {
                    self.drag = Drag::MoreTabs;
                }
                return;
            }
            if self.chrome.plus.contains(x, y) {
                self.drag = Drag::Plus;
                return;
            }
            if let Some(i) = self.chrome.tabs.iter().position(|t| t.rect.contains(x, y)) {
                match button {
                    MouseButton::Middle => self.close_tab_asking(i),
                    MouseButton::Left if self.chrome.tabs[i].close.contains(x, y) => self.drag = Drag::TabClose(i),
                    MouseButton::Left if self.click_count(x, y, clicks, button) >= 2 => self.start_rename(i),
                    MouseButton::Left => {
                        let slot = &self.chrome.tabs[i];
                        let grab = (x - slot.rect.x, y - slot.rect.y);
                        self.drag = Drag::Tab { index: i, start: (x, y), grab, moved: false };
                    }
                    MouseButton::Right => self.open_tab_menu(i, x, y),
                    _ => { self.non_keyboard_shortcut(chord); }
                }
            }
            return;
        }
        if let Some(pane) = self.pane_header_at(x, y) {
            if button == MouseButton::Left && !self.rearranging() {
                if let Some(index) = self.pane_at(x, y).and_then(|(_, rect)| self.inspector_buttons(pane, rect)).and_then(|buttons| buttons.iter().position(|b| b.contains(x, y))) {
                    self.focus_pane(pane);
                    return self.inspector_action(pane, index == 1);
                }
            }
            if button == MouseButton::Left && self.pane_at(x, y).and_then(|(_, rect)| self.macro_chip(pane, rect)).is_some_and(|r| r.contains(x, y)) {
                return self.stop_macro(crate::i18n::t("Macro cancelled"));
            }
            if button == MouseButton::Left && !self.rearranging() && self.task_rerun_at(x, y) == Some(pane) {
                self.focus_pane(pane);
                return self.rerun_task();
            }
            if button == MouseButton::Left && !self.rearranging() && self.pane_at(x, y).and_then(|(_, rect)| self.task_shell_button(pane, rect)).is_some_and(|r| r.contains(x, y)) {
                self.focus_pane(pane);
                return self.open_task_shell(pane);
            }
            if !self.rearranging() && self.pane_at(x, y).is_some_and(|(_, rect)| self.ssh_toolbar_click(pane, rect, x, y, button)) {
                return;
            }
            match button {
                MouseButton::Left => {
                    self.focus_pane(pane);
                    if self.click_count(x, y, clicks, button) >= 2 {
                        self.start_pane_rename(pane);
                    } else {
                        self.start_pane_drag(pane, x, y);
                    }
                }
                MouseButton::Right => {
                    self.focus_pane(pane);
                    self.open_terminal_menu(x, y);
                }
                _ => {}
            }
            return;
        }
        if button == MouseButton::Left && self.mouse_mods.alt && self.rearranging() {
            if let Some((pane, _)) = self.pane_at(x, y) {
                self.focus_pane(pane);
                self.start_pane_drag(pane, x, y);
                return;
            }
        }
        if let Some(s) = self.splitter_at(x, y) {
            self.drag = Drag::Splitter { path: s.path.clone(), axis: s.axis, span: s.span };
            return;
        }
        let Some((pane, rect)) = self.pane_at(x, y) else {
            self.non_keyboard_shortcut(chord);
            return;
        };
        if button == MouseButton::Left && self.git_view_pointer(pane, x, y, None) { return; }
        if self.file_viewers.contains_key(&pane) && button == MouseButton::Left { return self.viewer_click(pane, x, y); }
        if self.ssh_auth_click(pane, self.pane_terminal_rect(pane, rect), x, y, button) {
            if button == MouseButton::Left { self.focus_pane(pane); }
            return;
        }
        if self.broadcast.is_some() && y >= rect.bottom() - view::hint_height(self.ui())
            && self.broadcast_live(pane) && self.tabs.get(self.active).is_some_and(|tab| tab.root.contains(pane)) {
            self.broadcast = None;
            self.dirty = true;
            return;
        }
        self.focus_pane(pane);
        if button == MouseButton::Left && self.command_block_click(pane, rect, x, y) { return; }
        if button == MouseButton::Left && self.start_terminal_scrollbar_drag(x, y) { return; }
        let count = self.click_count(x, y, clicks, button);
        let press = crate::mouse_bindings::Press { pane, start: (x, y), button, clicks: count, mods: self.mouse_mods };
        if let Some(action) = self.bound_drag(&press) {
            self.drag = Drag::Pointer(press, action);
        } else {
            self.terminal_click(press, rect);
        }
    }

    fn terminal_click(&mut self, press: crate::mouse_bindings::Press, rect: Rect) {
        use crate::mouse_bindings::Gesture;
        let crate::mouse_bindings::Press { pane, start: (x, y), button, clicks, mods: held } = press;
        let chord = Chord { key: Key::Mouse(button), mods: held };
        let gesture = match clicks { 2 => Some(Gesture::DoubleClick), 3 => Some(Gesture::TripleClick), _ => None };
        let counted = gesture.map(|g| Chord { key: Key::Gesture(g, button), mods: held });
        let reporting = self.panes.get(&pane).is_some_and(|p| p.terminal.lock().mode().intersects(TermMode::MOUSE_MODE));
        for candidate in counted.into_iter().chain([chord]) {
            if self.pointer_binding_allowed(candidate, reporting) && self.non_keyboard_shortcut(candidate) { return; }
        }
        if !held.shift && self.report(pane, rect, MouseAction::Press(button), x, y, held) {
            self.drag = Drag::Report { pane, button };
            return;
        }
        match button {
            MouseButton::Left => {
                let n = clicks;
                let (line, col, side) = self.cell_at(pane, rect, x, y);
                let ty = match n {
                    1 if held.alt => SelectionType::Block,
                    1 => SelectionType::Simple,
                    2 => SelectionType::Semantic,
                    _ => SelectionType::Lines,
                };
                let mut had_selection = false;
                if let Some(p) = self.panes.get(&pane) {
                    let mut t = p.terminal.lock();
                    let point = t.viewport_point(line, col);
                    had_selection = t.has_selection();
                    if n == 1 && held.shift && had_selection {
                        t.update_selection(point, side);
                    } else {
                        t.start_selection(ty, point, side);
                        if n > 1 {
                            t.update_selection(point, side);
                        }
                    }
                }
                let open_link = self.link_modifier_held(held);
                if open_link {
                    self.hover_link = self.link_at(x, y);
                }
                let prompt_click = (!had_selection && n == 1 && held == Mods::NONE && self.config.terminal.click_moves_cursor).then_some((x, y));
                self.drag = Drag::Select { pane, button, open_link, prompt_click, scroll: None };
            }
            MouseButton::Right => match self.config.terminal.right_click {
                RightClick::Menu => self.open_terminal_menu(x, y),
                RightClick::Clipboard => {
                    if self.copy() {
                        self.clear_selection(pane);
                    } else {
                        self.request_paste();
                    }
                }
                RightClick::Paste => self.request_paste(),
                RightClick::Off => {}
            },
            MouseButton::Middle if self.config.terminal.paste_on_middle_click => self.middle_paste(pane),
            _ => {}
        }
    }

    fn on_up(&mut self, x: f32, y: f32, button: MouseButton) {
        if button == MouseButton::Left && std::mem::take(&mut self.undo_pressed) {
            if self.undo_hit(x, y) { self.undo_close(); }
            self.dirty = true;
            return;
        }
        if button == MouseButton::Left && self.primary_field_up() { return; }
        if button == MouseButton::Left && self.config_editor_mouse_up() {
            self.dirty = true;
            return;
        }
        if let Drag::Pointer(press, _) = self.drag {
            if press.button != button { return; }
            self.drag = Drag::None;
            if let Some(rect) = self.layout.panes.iter().find(|(id, _)| *id == press.pane).map(|(_, r)| *r) {
                self.terminal_click(press, rect);
            }
        }
        if matches!(self.drag, Drag::Select { button: owner, .. } | Drag::Report { button: owner, .. } if owner != button) { return; }
        if matches!(self.drag, Drag::SettingsScrollbar { .. } | Drag::TerminalScrollbar { .. }) && button != MouseButton::Left { return; }
        let drag = std::mem::replace(&mut self.drag, Drag::None);
        self.dirty = true;
        match drag {
            Drag::SidebarResize { width } if button == MouseButton::Left => self.save_sidebar_width(width),
            Drag::Pane { pane, moved: true, .. } if button == MouseButton::Left => self.finish_pane_drag(pane, x, y),
            Drag::Tab { index, moved, .. } if button == MouseButton::Left => self.finish_tab_drag(index, moved, x, y),
            Drag::SettingsScrollbar { page, grab } => self.drag_settings_scrollbar(page, grab, y),
            Drag::TerminalScrollbar { pane, grab } => self.drag_terminal_scrollbar(pane, grab, y),
            Drag::Select { pane, open_link, prompt_click, .. } => {
                let has = self.panes.get(&pane).is_some_and(|p| p.terminal.lock().has_selection());
                if !has {
                    self.clear_selection(pane);
                    if open_link && button == MouseButton::Left {
                        if let Some(link) = self.link_at(x, y).filter(|l| self.hover_link.as_ref() == Some(l)) {
                            return self.use_link(link, false);
                        }
                    }
                    if prompt_click.is_some_and(|(sx, sy)| (sx-x).abs().max((sy-y).abs()) < 3.0*self.ui()) {
                        self.click_input_cursor(pane, x, y);
                    }
                } else {
                    self.copy_from(pane, true);
                }
            }
            Drag::Report { pane, .. } => {
                if let Some(rect) = self.layout.panes.iter().find(|(id, _)| *id == pane).map(|(_, r)| *r) {
                    self.report(pane, rect, MouseAction::Release(button), x, y, Mods::NONE);
                }
            }
            Drag::Button(area) if self.hit_test(x, y) == area => self.run(match area {
                HitArea::Minimize => Action::MinimizeWindow,
                HitArea::Maximize => Action::ToggleMaximize,
                _ => Action::CloseWindow,
            }),
            Drag::TabClose(i) if self.chrome.tabs.get(i).is_some_and(|t| t.close.contains(x, y)) => self.close_tab_asking(i),
            Drag::TabProfiles if button == MouseButton::Left && self.chrome.tab_menu.contains(x, y) => {
                self.open_overlay(OverlayKind::TabProfiles);
            }
            Drag::MoreTabs if button == MouseButton::Left && self.chrome.more.contains(x, y) => self.run(Action::TabSwitcher),
            Drag::SettingsButton if button == MouseButton::Left && !self.tab_bar_hidden() && self.chrome.settings.contains(x, y) => {
                self.run(Action::Settings);
            }
            Drag::Plus if self.chrome.plus.contains(x, y) => self.open_default_tab(),
            Drag::SettingsCard(_) => self.dirty = true,
            _ => {}
        }
    }

    fn on_wheel(&mut self, dx: f32, dy: f32, pixels: Option<f32>) {
        if self.quick_selection.is_some() {
            return;
        }
        use crate::input::WheelDirection;
        if !dx.is_finite() || !dy.is_finite() { return; }
        let Some(direction) = WheelDirection::from_delta(dx, dy) else { return };
        let chord = Chord { key: Key::Wheel(direction), mods: self.mouse_mods };
        if self.capture_shortcut(chord) {
            return;
        }
        let vertical = matches!(direction, WheelDirection::Up | WheelDirection::Down);
        if vertical && self.update_wheel(dy) {
            return;
        }
        let (x, y) = self.mouse;
        if vertical && self.sidebar_wheel(x, y, dy, pixels) {
            return;
        }
        if self.files.is_some() {
            if vertical { self.files_wheel(dy, pixels); }
            return;
        }
        if self.settings.is_some() {
            if !self.non_keyboard_shortcut(chord) && vertical {
                self.settings_wheel(dy, pixels);
            }
            return;
        }
        let Some((pane, rect)) = self.pane_at(x, y) else {
            self.non_keyboard_shortcut(chord);
            return;
        };
        let lines = dy * if pixels.is_some() { 3.0 } else { self.config.mouse.wheel_lines() as f32 };
        if self.git_view_pointer(pane, x, y, Some(-lines.round() as isize)) { return; }
        if let Some(view) = self.file_viewers.get_mut(&pane) {
            if self.mouse_mods.ctrl && matches!(&*view.document, crate::file_viewer::Document::Image(_)) {
                view.zoom = (view.zoom * 1.2f32.powf(dy.clamp(-8.0, 8.0))).clamp(0.1, 16.0);
            } else if self.mouse_mods.shift || !vertical {
                view.left = view.left.saturating_add_signed((-(if vertical { dy } else { dx }) * 4.0).round() as isize);
            } else { view.scroll(-lines.round() as isize); }
            self.dirty = true;
            return;
        }
        if self.pane_header(pane, rect).contains(x, y) {
            self.non_keyboard_shortcut(chord);
            return;
        }
        if self.ssh_auth.contains_key(&pane) || self.ssh_host_keys.contains_key(&pane) {
            if vertical { self.ssh_auth_wheel(pane, self.pane_terminal_rect(pane, rect), dy); }
            return;
        }
        let action = match direction {
            WheelDirection::Up => MouseAction::WheelUp,
            WheelDirection::Down => MouseAction::WheelDown,
            WheelDirection::Left => MouseAction::WheelLeft,
            WheelDirection::Right => MouseAction::WheelRight,
        };
        let local_scroll = vertical && chord.mods.shift;
        let reporting = self.panes.get(&pane).is_some_and(|p| p.terminal.lock().mode().intersects(TermMode::MOUSE_MODE));
        if self.pointer_binding_allowed(chord, reporting) && self.non_keyboard_shortcut(chord)
            || !local_scroll && self.report(pane, rect, action, x, y, chord.mods)
            || !vertical
        {
            return;
        }
        let Some(p) = self.panes.get_mut(&pane) else { return };
        p.scroll_acc += lines;
        let lines = p.scroll_acc.trunc() as i32;
        if lines == 0 {
            return;
        }
        p.scroll_acc -= lines as f32;
        let mode = p.terminal.lock().mode();
        if !local_scroll && mode.contains(TermMode::ALT_SCREEN) && mode.contains(TermMode::ALTERNATE_SCROLL) {
            let seq: &[u8] = if lines > 0 { if mode.contains(TermMode::APP_CURSOR) { b"\x1bOA" } else { b"\x1b[A" } } else if mode.contains(TermMode::APP_CURSOR) { b"\x1bOB" } else { b"\x1b[B" };
            let bytes = seq.repeat(lines.unsigned_abs() as usize);
            self.effects.push(Effect::Write { pane, origin: None, bytes });
        } else {
            p.terminal.lock().scroll(Scroll::Delta(lines));
            self.dirty = true;
        }
    }

    pub fn hit_test(&self, x: f32, y: f32) -> HitArea {
        if self.pointer_owner() != crate::pointer::Owner::Base || self.tab_bar_hidden() {
            return HitArea::Client;
        }
        let c = &self.chrome;
        if c.min.contains(x, y) {
            HitArea::Minimize
        } else if c.max.contains(x, y) {
            HitArea::Maximize
        } else if c.close.contains(x, y) {
            HitArea::Close
        } else if c.caption.contains(x, y) && !c.plus.contains(x, y) && !c.more.contains(x, y) && !c.tab_menu.contains(x, y)
            && !c.settings.contains(x, y) && !c.tabs.iter().any(|t| t.rect.contains(x, y))
        {
            HitArea::Caption
        } else {
            HitArea::Client
        }
    }

    pub fn woken(&mut self) {
        self.refresh_tab_rules(false);
        self.drain_terminal_events();
        self.poll_viewer_requests();
        self.poll_close_probe();
        self.config_editor.poll(self.clock(), &self.wake);
        self.advance_macro(self.clock());
        self.update_announcer(self.clock());
        self.poll_group_results();
        self.poll_folders();
        self.finish_folder_actions();
        self.poll_match_notifications(self.clock());
        self.poll_panes(self.clock(), true);
        self.poll_background_activity(Instant::now());
        self.poll_new_workspace_folders();
        self.poll_git_status();
        self.dirty = true;
    }

    pub(crate) fn apply_terminal_event(&mut self, pane: PaneId, generation: u64, ev: VtEvent) {
        if self.panes.get(&pane).is_none_or(|p| p.generation != generation) { return; }
        match ev {
                VtEvent::Control(event) => self.mux_event(pane,event),
                VtEvent::Write(bytes) => {
                    if !self.multiplexers.routes.contains_key(&pane) { self.effects.push(Effect::Write { pane, origin: None, bytes }); }
                }
                VtEvent::Title(t) => {
                    if let Some(p) = self.panes.get_mut(&pane).filter(|p| p.profile.keep_tab_title != Some(true)) {
                        p.title = Some(t).filter(|t| !t.trim().is_empty() && !is_program_path(t));
                    }
                }
                VtEvent::ResetTitle => {
                    if let Some(p) = self.panes.get_mut(&pane).filter(|p| p.profile.keep_tab_title != Some(true)) {
                        p.title = None;
                    }
                }
                VtEvent::Bell => self.ring(pane),
                VtEvent::Notify { title, body, id, report } => self.program_notify(pane, title, body, id, report, true),
                VtEvent::ProgramWaiting(body) => self.program_notify(pane, crate::i18n::t("Waiting for input").into(), body, String::new(), Default::default(), false),
                VtEvent::CloseNotification(id) => self.close_program_note(pane, &id),
                VtEvent::ClipboardRead { selection, bell } => self.program_clipboard_read(pane, generation, selection, bell),
                VtEvent::Clipboard(text) => self.program_clipboard_write(pane, text),
                VtEvent::CommandRecorded(command) => self.record_command(pane, *command),
                VtEvent::CommandStarted { output_seq } => self.shell_command_started(pane, output_seq),
                VtEvent::CommandFinished { code, output_seq } => self.shell_command_finished(pane, code, output_seq),
        }
    }

    pub fn pane_clears_after_connect(&self, pane: PaneId) -> bool {
        self.panes.get(&pane).is_some_and(|p| p.profile.clear_after_connect == Some(true))
    }

    fn end_session_state(&mut self, pane: PaneId) {
        self.ssh_auth.remove(&pane);
        self.ssh_host_keys.remove(&pane);
        self.ssh_forwards.remove(&pane);
        self.ssh_forward_form.take_if(|form| form.pane == pane);
        self.overlay.take_if(|overlay| overlay.kind == OverlayKind::SshPorts(pane));
        self.offers.remove(&pane);
        self.prompts.remove(&pane);
        let Some(p) = self.panes.get_mut(&pane) else { return };
        p.cancel_layout_commands();
        p.correction = None;
        p.logging = false;
        p.log_override = None;
        p.status = Default::default();
        p.paste_progress.clear();
        p.command_started = None;
        p.ssh_connecting = false;
        p.files_only = false;
        p.folder.reset();
        p.pid = None;
    }

    fn settle_ended_session(&mut self, pane: PaneId, code: Option<u32>) {
        self.group_result(pane, false);
        self.abandon_file_reads(pane);
        self.flush_pane_events(pane);
        self.poll_background_activity(Instant::now());
        self.mux_event(pane,aster_vt::multiplexer::Event::Exit);
        self.cancel_session_input(pane);
        self.shell_command_session_ended(pane, code);
        if self.files.as_ref().is_some_and(|page| page.pane == pane) && self.panes.get(&pane).is_some_and(|p| p.files_only) {
            self.close_files();
        }
    }

    pub fn exited(&mut self, pane: PaneId, code: Option<u32>) {
        self.settle_ended_session(pane, code);
        let hidden = self.awaiting_undo(pane);
        let tab_key = self.all_tabs().find(|tab| tab.root.contains(pane)).map(|tab| tab.key);
        let options = self.options();
        let Some(p) = self.panes.get_mut(&pane) else { return };
        if p.exited.is_some() {
            return;
        }
        p.exited = Some(code);
        let files_only = p.files_only;
        self.end_session_state(pane);
        if hidden {
            self.finish_session_services(pane, code);
            return;
        }
        let Some(p) = self.panes.get_mut(&pane) else { return };
        let persistent = !files_only && p.profile.ssh.is_some() && p.profile.ssh_options.as_ref().and_then(|o| o.remote_session) == Some(true);
        let link_lost = persistent && code.is_none();
        let decision = p.profile.exit_decision(code);
        let failed = persistent && code == Some(255);
        if failed { p.disconnected = true; }
        match if link_lost { ExitDecision::Reconnect } else if failed || persistent && (code == Some(127) || decision == ExitDecision::Reconnect) { ExitDecision::Keep } else { decision } {
            ExitDecision::Close => self.close_pane(pane),
            ExitDecision::Reconnect if p.retry_launch.is_some() => {
                let cwd = p.retry_launch.as_ref().and_then(|launch| launch.cwd.clone());
                p.begin_generation(pane, options, cwd);
                let notice = if link_lost { crate::i18n::t("Link lost — reconnecting, programs keep running on the server") } else { crate::i18n::t("[Reconnecting in 1 second. Press any key to cancel.]") };
                p.terminal.lock().feed(format!("\r\n\x1b[0;2m{notice}\x1b[0m\r\n").as_bytes());
                p.title = None;
                let now = Instant::now();
                let delay = if link_lost { p.ssh_retry.delay(now) } else { RECONNECT_DELAY };
                p.reconnect_at = Some(now + delay);
                self.cancel_session_search(pane);
                self.schedule_timer();
            }
            _ => {
                let reconnects = p.reconnects_on_key();
                let notice = match (p.task_launch.is_some(), code) {
                    (_, _) if failed => crate::i18n::t("Disconnected — Enter to reconnect").to_owned(),
                    (_, Some(c)) if reconnects => crate::i18n::tf("[Process exited with code {code}. Press any key to reconnect.]", &[("code", &c.to_string())]),
                    (_, None) if reconnects => crate::i18n::t("[Process exited. Press any key to reconnect.]").to_owned(),
                    (_, Some(127)) if persistent => crate::i18n::t("The multiplexer is not installed on the server").to_owned(),
                    (true, Some(c)) => crate::i18n::tf("[Process exited with code {code}. Enter to rerun, S to open shell here.]", &[("code", &c.to_string())]),
                    (true, None) => crate::i18n::t("[Process exited. Enter to rerun, S to open shell here.]").to_owned(),
                    (false, Some(c)) => crate::i18n::tf("[Process exited with code {code}. Press any key to close.]", &[("code", &c.to_string())]),
                    (false, None) => crate::i18n::t("[Process exited. Press any key to close.]").to_owned(),
                };
                p.terminal.lock().feed(format!("\r\n\x1b[0;2m{notice}\x1b[0m\r\n").as_bytes());
            }
        }
        if let Some(p) = self.panes.get_mut(&pane) {
            p.activity_seq = p.terminal.lock().output_seq();
        }
        self.finish_session_services(pane, code);
        if let Some(key) = tab_key {
            self.notify_session_exit(key);
        }
        self.dirty = true;
    }

    fn cancel_focused_reconnect(&mut self) -> bool {
        let Some(pane) = self.focused_pane() else { return false };
        let Some(p) = self.panes.get_mut(&pane) else { return false };
        if p.reconnect_at.take().is_none() {
            return false;
        }
        self.ssh_status_cancelled(pane);
        let Some(p) = self.panes.get_mut(&pane) else { return false };
        let notice = crate::i18n::t("[Reconnect cancelled. Press any key to close.]");
        p.terminal.lock().feed(format!("\r\n\x1b[0;2m{notice}\x1b[0m\r\n").as_bytes());
        self.dirty = true;
        true
    }

    pub fn set_can_elevate(&mut self, can: bool) {
        self.can_elevate = can;
    }

    pub fn can_elevate(&self) -> bool {
        self.can_elevate
    }

    fn open_admin_tab(&mut self, mut profile: Profile) {
        let local = profile.is_local();
        if !self.can_elevate || !local {
            return;
        }
        profile.elevated = true;
        self.open_tab(profile);
    }

    pub fn spawn_failed(&mut self, pane: PaneId, message: &str) {
        if let Some(p) = self.panes.get(&pane) {
            p.terminal.lock().feed(format!("\x1b[31m{message}\x1b[0m\r\n").as_bytes());
            if matches!(p.profile.on_exit, OnExit::Auto | OnExit::Inherit) {
                self.settle_ended_session(pane, None);
                self.end_session_state(pane);
                self.end_file_transfers(pane);
                if let Some(p) = self.panes.get_mut(&pane) { p.exited = Some(None); }
                self.dirty = true;
            } else {
                self.exited(pane, None);
            }
        }
        let reconnect_at = self.panes.get(&pane).and_then(|p| p.reconnect_at);
        self.ssh_status_ended(pane, message.to_owned(), reconnect_at);
    }

    pub fn needs_redraw(&self) -> bool {
        self.dirty
    }

    pub(crate) fn mark_drawn(&mut self, now: Instant) {
        self.frame_cells.finish_frame(self.resizing);
        self.resizing = false;
        self.last_frame = Some(now);
        self.dirty = self.mask_pending || self.motion && self.animations();
        let mut title = std::mem::take(&mut self.title_buffer);
        title.clear();
        self.write_window_title(&mut title);
        if title.is_empty() { title.push_str("Aster"); }
        if title != self.title {
            if self.title.capacity() > 4096 && title.len() <= 4096 { self.title = title.clone(); }
            else { self.title.clone_from(&title); }
            self.effects.push(Effect::Title(title.clone()));
        }
        if title.capacity() <= 4096 { self.title_buffer = title; }
        self.schedule_timer_at(now);
    }

    pub(crate) fn schedule_timer(&mut self) {
        self.schedule_timer_at(self.clock());
    }

    pub(crate) fn schedule_timer_at(&mut self, now: Instant) {
        #[cfg(test)]
        tests::TIMER_PASSES.set(tests::TIMER_PASSES.get() + 1);
        let next = [
            self.blinking().then(|| self.blink.deadline()),
            self.bell.map(|(_, start)| start + BELL_FLASH),
            self.workspace_offers.front().and_then(|offer| offer.until),
            self.pending_closes.iter().map(|pending| pending.until).min(),
            self.tab_toast.as_ref().map(|toast| toast.deadline(now, self.animations())),
            self.all_tabs().filter_map(|t| t.command_watch.deadline()).min(),
            self.output_watch_deadline(now),
            self.panes.values().filter_map(|p| p.folder.due).min(),
            self.panes.values().filter_map(|p| p.reconnect_at).min(),
            self.running_macro.as_ref().and_then(|run| run.timer(now)),
            self.announcer.due,
            self.document_cache.due,
            self.session_search.due,
            self.pane_search.due,
            self.shortcut_capture_deadline(),
            self.key_table.as_ref().and_then(|t| t.deadline),
            self.inspector_deadline(),
            self.rewind.as_ref().map(|_| now + Duration::from_secs(1)),
            self.pane_status_deadline(now),
            self.panes.values().filter(|p| p.layout_ready()).filter_map(|p| p.layout_due).min(),
            self.panes.values().filter_map(|p| p.resize_until).min(),
            self.image_deadline,
            self.config_editor.deadline(),
            self.selection_scroll_deadline(),
            self.panes.values().any(|p| !p.paste_progress.is_empty()).then(|| now + Duration::from_millis(60)),
            self.chord_hint.deadline(),
            self.setting_tip.due,
        ].into_iter().flatten().min();
        if let Some(due) = next { self.arm_timer(now, due); }
    }

    pub(crate) fn arm_timer(&mut self, now: Instant, due: Instant) {
        if self.timer_due.is_none_or(|armed| due < armed) {
            let left = due.saturating_duration_since(now).as_millis().max(1) as u32;
            self.effects.push(Effect::Timer(left));
            self.timer_due = Some(due);
        }
    }

    pub(crate) fn set_ime_area(&mut self, r: Rect) {
        if r != self.ime_area {
            self.ime_area = r;
            self.effects.push(Effect::ImeArea(r));
        }
    }

    pub(crate) fn push(&mut self, e: Effect) {
        self.effects.push(e);
    }

    pub(crate) fn push_save_config(&mut self) {
        self.settings_display.clear();
        if self.config.read_only() {
            return self.warn_read_only_config();
        }
        let text = self.config.to_text();
        self.effects.push(Effect::SaveConfig(text));
    }

    pub fn warn_read_only_config(&mut self) {
        if self.config.read_only() {
            self.toast(self.config.read_only_message(), Duration::from_secs(8));
        }
    }

    pub fn recycle_effects(&mut self, mut drained: Vec<Effect>) {
        if drained.is_empty() && drained.capacity() <= 256 && drained.capacity() > self.effects.capacity() {
            drained.append(&mut self.effects);
            self.effects = drained;
        }
    }

    pub fn take_effects(&mut self) -> Vec<Effect> {
        self.check_paste_focus();
        if self.effects.is_empty() { return Vec::new(); }
        let mut effects = std::mem::take(&mut self.effects);
        for effect in &mut effects {
            match effect {
                Effect::Write {pane,bytes,..} => if let Some(&(source,remote)) = self.multiplexers.routes.get(pane) { *pane = source; *bytes = aster_vt::multiplexer::input(remote,bytes); },
                Effect::StreamPaste {pane,job,..} => if let Some(&(source,remote)) = self.multiplexers.routes.get(pane) { *pane = source; job.remote_pane = Some(remote); },
                _ => {}
            }
        }
        effects
    }
}

pub fn dropped_text(profile: &Profile, paths: &[String]) -> String {
    use aster_proto::quote::{quote_paths, shell_kind, ShellKind};
    let wsl = profile.is_wsl();
    let kind = if profile.ssh.is_some() || wsl { ShellKind::Unix } else { shell_kind(&profile.command) };
    let paths: Vec<String> = paths.iter().map(|p| if wsl { wsl_path(p) } else { p.clone() }).collect();
    quote_paths(&paths, kind)
}

pub fn wsl_path(path: &str) -> String {
    let b = path.as_bytes();
    if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
        format!("/mnt/{}{}", (b[0] as char).to_ascii_lowercase(), path[2..].replace('\\', "/"))
    } else {
        path.to_owned()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HoverLink {
    pub explicit: bool,
    pub pane: PaneId,
    pub segments: Vec<(usize, usize, usize)>,
    pub target: String,
}

pub fn is_program_path(title: &str) -> bool {
    let t = title.trim().to_ascii_lowercase();
    let bytes = t.as_bytes();
    bytes.len() > 3 && bytes[1] == b':' && matches!(bytes[2], b'\\' | b'/') && t.ends_with(".exe")
}

pub fn open_target(target: &str) -> String {
    crate::file_location::split(target).0.to_owned()
}

pub fn inherit_cwd(profile: &Profile, inherited: Option<String>, home: Option<String>) -> (Vec<String>, Option<String>) {
    let mut args = profile.args.clone();
    if let Some(dir) = inherited.as_ref().or(profile.cwd.as_ref()).filter(|dir| dir.starts_with('/')) {
        if let Some(next) = args.iter().position(|a| a == "--cd").and_then(|i| args.get_mut(i + 1)) {
            next.clone_from(dir);
            return (args, profile.cwd.clone().filter(|cwd| !cwd.starts_with('/')).or(home));
        }
    }
    let Some(dir) = inherited else { return (args, profile.cwd.clone().or(home)) };
    if (cfg!(windows) || !profile.is_local()) && dir.starts_with('/') {
        return (args, profile.cwd.clone().or(home));
    }
    (args, Some(dir))
}

#[path = "shortcut_input.rs"]
mod shortcut_input;

#[cfg(test)]
#[path = "../test/app.rs"]
mod tests;

pub fn report_url() -> String {
    let body = format!("**What happened**\n\n\n**What you expected**\n\n\n**Steps**\n\n1. \n\n---\nAster {} on {} {}", env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH);
    let encoded: String = body
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => char::from(b).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect();
    format!("https://github.com/brano-san/Aster/issues/new?body={encoded}")
}
