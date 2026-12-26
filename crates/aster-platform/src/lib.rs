pub mod accept;
pub mod atomic_file;
pub mod capture;
pub mod child_pipe;
pub mod config_lock;
pub mod chunk_reader;
pub mod host;
pub mod key_layout;
pub mod window_wake;
mod host_backlog;
pub mod graphics_file;
pub mod http;
pub mod instance;
pub use aster_core::font_faces::FontFace;
pub mod shell_hooks;
pub mod spawn_lock;
pub const BASH_MARKS: &str = include_str!("bash_marks.sh");
pub const BASH_LOGIN_BRIDGE: &str = "source \"$ASTER_BASH_RC\"; __aster_prepare_prompt";
pub const ZSH_MARKS: &str = include_str!("zsh_marks.sh");
pub const FISH_MARKS: &str = include_str!("fish_marks.fish");
pub mod monitors;
pub mod presentation;
pub mod open_queue;
pub mod byte_credit;
pub mod text_index;

#[cfg(test)]
#[path = "../test/prerequisite.rs"]
mod prerequisite;

use aster_core::input::{CursorIcon, Event, HitArea, PasteTarget};
use aster_core::profile::Profile;
use aster_gfx::atlas::Slot;
use aster_gfx::render::{DrawList, Rect};
use aster_gfx::text::TextBackend;
use std::fmt;
use std::io::{Read, Write};
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct PlatformError {
    pub code: i64,
    pub message: String,
}

impl PlatformError {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }

    pub fn localized(&self) -> String {
        let code = self.code as u32;
        let raw = if cfg!(windows) && code & 0xffff_0000 == 0x8007_0000 {
            (code & 0xffff) as i32
        } else {
            i32::try_from(self.code).unwrap_or(-1)
        };
        aster_core::i18n::platform_error(std::io::Error::from_raw_os_error(raw).kind(), &self.message)
    }
}

impl fmt::Display for PlatformError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} (0x{:08X})", self.message, self.code as u32)
    }
}

impl std::error::Error for PlatformError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Placement {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub maximized: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Top,
    Bottom,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Surface {
    pub translucent: bool,
    pub backdrop: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DockSpec {
    pub edge: Edge,
    pub fill: f32,
    pub space: f32,
    pub on_top: bool,
    pub screen: aster_core::config::DockScreen,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DockSlide {
    pub x: i32,
    pub shown_y: i32,
    pub hidden_y: i32,
}

impl DockSlide {
    pub fn top((x, y, _, height): (i32, i32, i32, i32), monitor_top: i32) -> Self {
        Self { x, shown_y: y, hidden_y: monitor_top.saturating_sub(height) }
    }
}

pub fn dock_rect(work: (i32, i32, i32, i32), spec: DockSpec) -> (i32, i32, i32, i32) {
    let (x, y, w, h) = work;
    let fill = spec.fill.clamp(0.05, 1.0);
    let space = spec.space.clamp(0.2, 1.0);
    match spec.edge {
        Edge::Top | Edge::Bottom => {
            let (dw, dh) = ((w as f32 * space).round() as i32, (h as f32 * fill).round() as i32);
            let dx = x + (w - dw) / 2;
            let dy = if spec.edge == Edge::Top { y } else { y + h - dh };
            (dx, dy, dw, dh)
        }
        Edge::Left | Edge::Right => {
            let (dw, dh) = ((w as f32 * fill).round() as i32, (h as f32 * space).round() as i32);
            let dy = y + (h - dh) / 2;
            let dx = if spec.edge == Edge::Left { x } else { x + w - dw };
            (dx, dy, dw, dh)
        }
    }
}

#[derive(Clone, Debug)]
pub struct WindowOptions {
    pub frame: aster_core::config::WindowFrame,
    pub title: String,
    pub placement: Option<Placement>,
    pub dark: bool,
    pub visible: bool,
}

pub type WindowId = u64;
pub type OpenId = u64;

pub trait Waker: Clone + Send + Sync + 'static {
    fn wake(&self);
    fn wake_window(&self, _window: WindowId) { self.wake(); }
    fn wake_effects(&self, window: WindowId) { self.wake_window(window); }
}

pub const MAX_CLIPBOARD_IMAGE: usize = 64 * 1024 * 1024;

pub enum ClipboardData { Text(String), ReservedText(String, byte_credit::Credit), Png(Vec<u8>), Dib(Vec<u8>) }
pub type ClipboardFailure = std::sync::Arc<dyn Fn() + Send + Sync>;
pub type ClipboardReceiver = Box<dyn FnOnce(std::io::Result<ClipboardData>) + Send>;

pub trait Window {
    fn id(&self) -> WindowId;
    fn accessibility_active(&self) -> bool { false }
    fn update_accessibility(&self, _tree: aster_core::accessibility::Tree) {}
    fn size(&self) -> (u32, u32);
    fn set_client_size(&self, width: u32, height: u32);
    fn restore_placement(&self, placement: Placement);
    fn scale(&self) -> f32;
    fn request_redraw(&self);
    fn set_title(&self, title: &str);
    fn set_cursor(&self, cursor: CursorIcon);
    fn begin_move(&self);
    fn minimize(&self);
    fn toggle_maximize(&self);
    fn is_maximized(&self) -> bool;
    fn toggle_fullscreen(&self);
    fn is_fullscreen(&self) -> bool;
    fn close(&self);
    fn request_quit(&self) {}
    fn activate(&self);
    fn open_window(&self, opts: WindowOptions);
    fn open_window_for(&self, _request: OpenId, opts: WindowOptions) { self.open_window(opts); }
    fn placement(&self) -> Placement;
    const USES_PRIMARY_SELECTION: bool;
    fn set_primary_selection(&self, text: &str);
    fn primary_selection_text(&self, target: PasteTarget) -> Option<String>;
    fn terminal_clipboard(&self, images: bool, receive: ClipboardReceiver) -> std::io::Result<()>;
    fn set_clipboard_failure(&self, _failure: ClipboardFailure) {}
    fn clipboard_queue(&self) -> Option<aster_core::folders::ClipboardQueue> { None }
    fn set_clipboard_text(&self, text: &str);
    fn set_clipboard_html(&self, text: &str, html: &str);
    fn set_ime_area(&self, area: Rect);
    fn is_dark_mode(&self) -> bool;
    fn set_dark(&self, dark: bool);
    fn set_timer(&self, ms: u32);
    fn request_attention(&self);
    fn notify(&self, _notification: aster_core::notifications::Notification) {}
    fn withdraw_notification(&self, _ticket: u64) {}
    fn set_surface(&self, backdrop: aster_core::config::Backdrop, blur: f32) -> Surface;
    fn set_visible(&self, visible: bool);
    fn set_frame(&self, frame: aster_core::config::WindowFrame);
    fn is_visible(&self) -> bool;
    fn can_draw(&self) -> bool { self.is_visible() }
    fn is_foreground(&self) -> bool;
    fn dock(&self, spec: Option<DockSpec>);
    fn dock_slide(&self) -> Option<DockSlide> { None }
    fn screen_position(&self) -> Option<(i32, i32)> { None }
    fn set_position(&self, _x: i32, _y: i32) -> bool { false }
    fn set_global_hotkey(&self, key: Option<(aster_core::input::Key, aster_core::input::Mods)>, report: Box<dyn FnOnce(bool) + Send>);
    fn set_progress(&self, progress: Option<aster_core::app::Progress>);
}

pub trait WindowHandler<W: WindowSystem> {
    fn tray_enabled(&self) -> bool { false }
    fn quitting(&mut self, _quitting: bool) {}
    fn confirming_close(&self, _window: &W::Window) -> bool { false }
    fn notification_window(&mut self, original: WindowId, _target: aster_core::notifications::Target, _consume: bool) -> Option<WindowId> { Some(original) }
    fn notification_event(&mut self, original: WindowId, event: &Event) -> Option<WindowId> {
        match *event {
            Event::NotificationClicked(target) => self.notification_window(original, target, true),
            Event::NotificationEnded(target, reason) => self.notification_window(original, target, reason != aster_core::notifications::NotificationEnd::TimedOut),
            _ => Some(original),
        }
    }
    fn background_woken(&mut self) -> bool { false }
    fn background_hotkey(&self) -> Option<(aster_core::input::Key, aster_core::input::Mods)> { None }
    fn created(&mut self, window: &W::Window, restored: bool) -> aster_core::config::StartState;
    fn created_for(&mut self, window: &W::Window, restored: bool, _request: Option<OpenId>) -> aster_core::config::StartState {
        self.created(window, restored)
    }
    fn open_failed(&mut self, _request: Option<OpenId>) {}
    fn event(&mut self, window: &W::Window, event: Event);
    fn take_session_save(&mut self) -> Option<std::sync::mpsc::Receiver<()>> { None }
    fn hit_test(&mut self, window: &W::Window, x: f32, y: f32) -> HitArea;
    fn redraw(&mut self, window: &W::Window);
    fn before_wake(&mut self) {}
    fn before_wait(&mut self, _now: std::time::Instant) -> Option<std::time::Instant> { None }
    fn woken(&mut self, window: &W::Window);
    fn effects_ready(&mut self, window: &W::Window) { self.woken(window); }
    fn destroyed(&mut self, window: &W::Window);
}

pub trait WindowSystem: Sized + 'static {
    type Window: Window;
    type Waker: Waker;
    fn new() -> Result<Self, PlatformError>;
    fn waker(&self) -> Self::Waker;
    fn run<H: WindowHandler<Self>>(self, first: WindowOptions, handler: H) -> Result<(), PlatformError>;
}

#[derive(Debug)]
pub enum RenderError {
    DeviceLost,
    Other(PlatformError),
}

pub trait Renderer: Sized {
    type Window;
    type Device: 'static;
    fn device(software: bool) -> Result<Self::Device, PlatformError>;
    fn device_lost(device: &Self::Device) -> bool;
    fn new(device: &Self::Device, window: &Self::Window, atlas_size: u32) -> Result<Self, PlatformError>;
    fn resize(&mut self, width: u32, height: u32);
    fn upload(&mut self, slot: Slot, rgba: &[u8]);
    fn render(&mut self, list: &DrawList) -> Result<(), RenderError>;
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SpawnRequest {
    pub system_console: bool,
    pub command: String,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub env: Vec<(String, String)>,
    pub local_environment: Option<Box<aster_core::environment::LocalEnvironment>>,
    pub cols: u16,
    pub rows: u16,
}

pub type TransferWriter = std::sync::Arc<dyn Fn(Vec<u8>, aster_proto::transfer_write::Receipt) -> std::io::Result<()> + Send + Sync>;
pub type KeySender = Box<dyn Fn(Vec<u8>) -> std::io::Result<()> + Send>;
pub type ProtectedWriter = Box<dyn Fn(Vec<u8>) -> std::io::Result<()> + Send>;

pub mod host_transfer;

#[derive(Default)]
pub struct LoginGate {
    ready: std::sync::atomic::AtomicBool,
    notify: std::sync::Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl LoginGate {
    pub fn ready(&self) -> bool { self.ready.load(std::sync::atomic::Ordering::Acquire) }

    pub fn complete(&self) {
        self.ready.store(true, std::sync::atomic::Ordering::Release);
        let notify = self.notify.lock().unwrap().take();
        if let Some(notify) = notify { notify(); }
    }

    pub fn on_ready(&self, notify: Box<dyn FnOnce() + Send>) {
        let mut slot = self.notify.lock().unwrap();
        if self.ready() {
            drop(slot);
            notify();
        } else {
            *slot = Some(notify);
        }
    }
}

pub trait Pty: Send + Sync {
    fn on_login(&self, notify: Box<dyn FnOnce() + Send>) { notify(); }
    fn login_ready(&self) -> bool { true }
    fn typed(&self, login: &std::sync::Arc<LoginGate>) { login.complete(); }
    fn key_sender(&self) -> Option<KeySender> { None }
    fn transfer_writer(&self) -> Option<TransferWriter> { None }
    fn batch_keys(&self) -> bool { false }
    fn output_may_stay_open(&self) -> bool { false }
    fn repaints_on_resize(&self) -> bool { false }
    fn handover_master(&self) -> Option<std::fs::File> { None }
    fn handover_startup(&self) -> Option<&std::path::Path> { None }
    fn wake_host_reader(&self) {}
    fn host_readable(&self) -> std::io::Result<bool> { Ok(true) }
    fn protected_writer(&self) -> Option<ProtectedWriter> { None }
    fn resize(&self, cols: u16, rows: u16);
    fn force_resize(&self, cols: u16, rows: u16) {
        self.resize(if cols > 2 { cols - 1 } else { cols + 1 }, rows);
        self.resize(cols, rows);
    }
    fn kill(&self);
    fn pid(&self) -> u32;
    fn host_session_id(&self) -> Option<u64> { None }
    fn lost_host_session(&self) -> Option<u64> { None }
    fn detach(&self) {}
    fn wait_host_close(&self, _timeout: std::time::Duration) -> bool { true }
}

pub trait OutputReader: Read + Send + std::any::Any {}

impl<T: Read + Send + std::any::Any> OutputReader for T {}

pub struct Spawned {
    pub pty: Box<dyn Pty>,
    pub reader: Box<dyn OutputReader>,
    pub writer: Box<dyn Write + Send>,
    pub raw: Option<Box<dyn Write + Send>>,
    pub wait: Box<dyn FnOnce() -> Option<u32> + Send>,
}

pub const INSTALLATION_QUIT: &str = "aster-installation-quit";

pub trait Platform: 'static {
    const TRAY_SUPPORTED: bool = false;
    type SleepGuard;
    fn inhibit_sleep() -> Self::SleepGuard;
    type Windows: WindowSystem;
    type Renderer: Renderer<Window = <Self::Windows as WindowSystem>::Window>;
    type Text: TextBackend;
    fn text() -> Result<Self::Text, PlatformError>;
    fn resolve_host(host: &str, port: u16) -> std::io::Result<Vec<std::net::SocketAddr>> {
        std::net::ToSocketAddrs::to_socket_addrs(&(host, port)).map(Iterator::collect)
    }

    fn read_graphics_file(path: &std::path::Path, remove: bool, limit: usize) -> std::io::Result<Vec<u8>>;

    fn prepare_child(_command: &mut std::process::Command) {}
    fn prepare_relaunch(command: &mut std::process::Command) { Self::prepare_child(command); }
    fn child_command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
        let mut command = std::process::Command::new(program);
        Self::prepare_child(&mut command);
        command
    }
    fn hidden_command(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
        Self::child_command(program)
    }
    fn proxy_command(script: &str) -> std::io::Result<std::process::Command> {
        let mut command = Self::hidden_command("sh");
        command.arg("-c").arg(script);
        Ok(command)
    }
    fn slept() -> std::time::Duration { std::time::Duration::ZERO }
    fn local_datetime(epoch: u64) -> Option<[u16; 6]>;
    fn local_hms(epoch: u64) -> Option<[u16; 3]> {
        Self::local_datetime(epoch).map(|[_, _, _, h, m, s]| [h, m, s])
    }
    fn font_faces(family: &str) -> Vec<FontFace>;
    fn font_families(monospace: bool) -> Vec<String>;
    fn shells() -> Vec<Profile>;
    fn spawn(req: &SpawnRequest) -> Result<Spawned, PlatformError>;
    fn attach_delegated_console(_token: &str) -> Result<Spawned, PlatformError> {
        Err(PlatformError::new(0, "console delegation is unsupported"))
    }
    fn child_pipe(reader: std::io::PipeReader) -> std::io::Result<child_pipe::Pipe>;
    fn child_input(writer: std::io::PipeWriter) -> std::io::Result<child_pipe::Sink>;
    fn file_id(file: &std::fs::File) -> std::io::Result<(u64, u64)>;
    fn spawn_task(command: &mut std::process::Command) -> std::io::Result<child_pipe::Task>;
    fn spawn_extension(command: &mut std::process::Command) -> std::io::Result<std::process::Child>;
    fn config_dir() -> Option<PathBuf>;
    fn home_dir() -> Option<PathBuf>;
    fn open(target: &str);
    fn open_with(target: &str, done: open_queue::Completion);
    fn executable_type(path: &std::path::Path) -> bool;
    fn has_association(_path: &std::path::Path) -> bool { true }

    fn reveal_file(path: &std::path::Path) {
        if let Some(parent) = path.parent() {
            Self::open(&parent.to_string_lossy());
        }
    }
    fn ssh_command() -> Option<String>;
    fn process_cwd(pid: u32) -> Option<String>;
    fn probe_children(pids: &[u32]) -> std::io::Result<Vec<String>>;
    fn foreground_child(pid: u32) -> Option<(u32, String)>;
    fn foreground_children(pids: &[u32]) -> Vec<Option<(u32, String)>> {
        pids.iter().copied().map(Self::foreground_child).collect()
    }
    fn instance_queries(wake: std::sync::Arc<dyn Fn() + Send + Sync>, queries: instance::QuerySink) -> Option<instance::LaunchInbox>;
    fn instance_query(message: &str) -> std::io::Result<String>;
    fn delegated_instance_listen(_wake: std::sync::Arc<dyn Fn() + Send + Sync>) -> Option<instance::LaunchInbox> { None }
    fn delegated_instance_send(_message: &str) -> bool { false }
    fn set_explorer_menu(label: &str, enabled: bool) -> bool;
    fn update_launcher(_profiles: &[String], _install: Option<bool>) -> std::io::Result<bool> { Ok(false) }
    fn set_autostart(enabled: bool, args: &[&str]) -> std::io::Result<()>;
    fn set_explorer_paste_menu(_label: &str, _enabled: bool) -> bool { true }
    fn start_menu_shortcut(_change: Option<bool>) -> Result<bool, PlatformError> { Ok(false) }
    fn installation_state() -> aster_core::installation::State { Default::default() }
    fn default_terminal_state() -> Result<aster_core::default_terminal::State, PlatformError> { Ok(Default::default()) }
    fn set_default_terminal(_enabled: bool) -> Result<aster_core::default_terminal::State, PlatformError> { Ok(Default::default()) }
    fn start_user_install() -> std::io::Result<()> { Err(std::io::ErrorKind::Unsupported.into()) }
    fn update_install_registration(_path: &std::path::Path, _version: &str) -> std::io::Result<()> { Ok(()) }
    #[cfg(target_os = "linux")]
    fn url_scheme_registered() -> bool;
    fn set_url_scheme(_enabled: bool) -> bool { true }
    fn set_jump_list(_list: &aster_core::jump_list::JumpList) -> Result<(), PlatformError> { Ok(()) }
    fn beep() -> bool;
    fn can_elevate() -> bool;
    fn spawn_elevated(req: &SpawnRequest) -> Result<Spawned, PlatformError>;
    fn connect_host(base: &str) -> Result<(host::Reader, host::Writer), PlatformError>;
    fn pty_host_endpoint() -> std::io::Result<String>;
    fn listen_pty_host(endpoint: &str) -> std::io::Result<Box<dyn host::persistent::Listener>>;
    fn connect_pty_host(endpoint: &str) -> std::io::Result<host::persistent::Connection>;
    fn start_pty_host(endpoint: &str) -> std::io::Result<()>;
    fn create_private_file(path: &std::path::Path) -> std::io::Result<std::fs::File> { Self::create_pty_host_token(path) }
    fn create_private_log(path: &std::path::Path) -> std::io::Result<std::fs::File> { Self::create_private_file(path) }
    fn create_pty_host_token(path: &std::path::Path) -> std::io::Result<std::fs::File>;
    fn downloads_dir() -> Option<PathBuf>;
    fn secret_get(key: &str) -> Option<String>;
    fn secret_get_while(key: &str, active: &dyn Fn() -> bool) -> Option<String> {
        if active() { Self::secret_get(key).filter(|_| active()) } else { None }
    }
    fn secret_set(key: &str, value: &str) -> bool;
    fn secret_delete(key: &str) { let _ = Self::try_secret_delete(key); }
    fn try_secret_delete(key: &str) -> bool;
    fn ui_language() -> String;
    fn session_info() -> std::io::Result<aster_core::session_info::SystemInfo>;
    fn os_version() -> String {
        String::new()
    }
    fn http_request(method: &str, url: &str, headers: &[(String, String)], body: &[u8], active: &dyn Fn() -> bool) -> Result<http::Response, PlatformError>;
    fn download(url: &str, out: &mut dyn Write, progress: &mut dyn FnMut(u64, Option<u64>) -> bool) -> Result<(), PlatformError>;
    fn wait_exit(pid: u32, limit: std::time::Duration);
    fn run_elevated(args: &[String]) -> Result<u32, PlatformError>;
    fn delete_at_reboot(path: &std::path::Path);
}

#[cfg(test)]
#[path = "../test/dock.rs"]
mod tests;
