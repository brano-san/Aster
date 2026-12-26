use aster_core::app::Progress;
use aster_core::config::{Backdrop, WindowFrame};
use aster_core::input::{CursorIcon, Key, Mods, PasteTarget};
use aster_core::profile::Profile;
use aster_gfx::atlas::Slot;
use aster_gfx::render::{DrawList, Rect};
use aster_platform::*;
use std::cell::{Cell, RefCell};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

pub(super) struct Fake;
pub(super) struct Windows;

#[derive(Clone)]
pub(super) struct Idle;

impl Waker for Idle {
    fn wake(&self) {}
}

#[derive(Default)]
pub(super) struct Screen {
    pub id: WindowId,
    pub listening: bool,
    pub trees: Cell<usize>,
    pub calls: RefCell<Vec<String>>,
}

impl Screen {
    pub fn new(id: WindowId) -> Self { Self { id, ..Self::default() } }
    pub fn closed(&self) -> bool { self.calls.borrow().iter().any(|call| call == "close") }
    fn record(&self, call: impl Into<String>) { self.calls.borrow_mut().push(call.into()); }
}

impl Window for Screen {
    const USES_PRIMARY_SELECTION: bool = false;
    fn accessibility_active(&self) -> bool { self.listening }
    fn update_accessibility(&self, _: aster_core::accessibility::Tree) { self.trees.set(self.trees.get() + 1); }
    fn id(&self) -> WindowId { self.id }
    fn size(&self) -> (u32, u32) { (1000, 700) }
    fn set_client_size(&self, _: u32, _: u32) {}
    fn restore_placement(&self, _: Placement) {}
    fn scale(&self) -> f32 { 1.0 }
    fn request_redraw(&self) {}
    fn set_title(&self, title: &str) { self.record(format!("title {title}")); }
    fn set_cursor(&self, _: CursorIcon) {}
    fn begin_move(&self) {}
    fn minimize(&self) {}
    fn toggle_maximize(&self) {}
    fn is_maximized(&self) -> bool { false }
    fn toggle_fullscreen(&self) {}
    fn is_fullscreen(&self) -> bool { false }
    fn close(&self) { self.record("close"); }
    fn activate(&self) {}
    fn open_window(&self, _: WindowOptions) {}
    fn placement(&self) -> Placement { Placement::default() }
    fn set_primary_selection(&self, _: &str) {}
    fn primary_selection_text(&self, _: PasteTarget) -> Option<String> { None }
    fn terminal_clipboard(&self, _: bool, _: ClipboardReceiver) -> io::Result<()> { Ok(()) }
    fn set_clipboard_text(&self, text: &str) { self.record(format!("copy {text}")); }
    fn set_clipboard_html(&self, _: &str, _: &str) {}
    fn set_ime_area(&self, _: Rect) {}
    fn is_dark_mode(&self) -> bool { true }
    fn set_dark(&self, _: bool) {}
    fn set_timer(&self, _: u32) {}
    fn request_attention(&self) {}
    fn set_surface(&self, _: Backdrop, _: f32) -> Surface { Surface::default() }
    fn set_visible(&self, _: bool) {}
    fn set_frame(&self, _: WindowFrame) {}
    fn is_visible(&self) -> bool { true }
    fn is_foreground(&self) -> bool { true }
    fn dock(&self, _: Option<DockSpec>) {}
    fn set_global_hotkey(&self, _: Option<(Key, Mods)>, _: Box<dyn FnOnce(bool) + Send>) {}
    fn set_progress(&self, _: Option<Progress>) {}
}

impl WindowSystem for Windows {
    type Window = Screen;
    type Waker = Idle;
    fn new() -> Result<Self, PlatformError> { Ok(Self) }
    fn waker(&self) -> Idle { Idle }
    fn run<H: WindowHandler<Self>>(self, _: WindowOptions, _: H) -> Result<(), PlatformError> { Ok(()) }
}

pub(super) struct Canvas;

impl Renderer for Canvas {
    type Window = Screen;
    type Device = ();
    fn device(_: bool) -> Result<(), PlatformError> { Ok(()) }
    fn device_lost((): &()) -> bool { false }
    fn new((): &(), _: &Screen, _: u32) -> Result<Self, PlatformError> { Ok(Self) }
    fn resize(&mut self, _: u32, _: u32) {}
    fn upload(&mut self, _: Slot, _: &[u8]) {}
    fn render(&mut self, _: &DrawList) -> Result<(), RenderError> { Ok(()) }
}

type Stop = Arc<Mutex<Option<crossbeam_channel::Sender<()>>>>;

#[derive(Default)]
pub(super) struct Shell {
    command: String,
    pub gate: Mutex<()>,
    typed: Mutex<Vec<u8>>,
    running: Mutex<Vec<Stop>>,
}

static SHELLS: Mutex<Vec<Arc<Shell>>> = Mutex::new(Vec::new());

thread_local! {
    static CURRENT: RefCell<String> = const { RefCell::new(String::new()) };
}

impl Shell {
    pub fn install() -> Arc<Self> {
        static NEXT: AtomicUsize = AtomicUsize::new(1);
        let shell = Arc::new(Self { command: format!("shell-{}", NEXT.fetch_add(1, Ordering::Relaxed)), ..Self::default() });
        CURRENT.set(shell.command.clone());
        SHELLS.lock().unwrap().push(shell.clone());
        shell
    }

    pub fn typed(&self) -> String { String::from_utf8_lossy(&self.typed.lock().unwrap()).into_owned() }
    pub fn alive(&self) -> usize { self.running.lock().unwrap().iter().filter(|stop| stop.lock().unwrap().is_some()).count() }
    pub fn exit(&self) { for stop in &*self.running.lock().unwrap() { stop.lock().unwrap().take(); } }
}

struct Console(Stop);
struct Quiet(crossbeam_channel::Receiver<()>);
struct Record(Arc<Shell>);

impl Pty for Console {
    fn resize(&self, _: u16, _: u16) {}
    fn kill(&self) { self.0.lock().unwrap().take(); }
    fn pid(&self) -> u32 { 0 }
}

impl io::Read for Quiet {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> { let _ = self.0.recv(); Ok(0) }
}

impl Write for Record {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.typed.lock().unwrap().extend(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> { Ok(()) }
}

fn refused<T>() -> Result<T, PlatformError> { Err(PlatformError::new(0, "fake")) }
fn unsupported<T>() -> io::Result<T> { Err(io::ErrorKind::Unsupported.into()) }

impl Platform for Fake {
    type SleepGuard = ();
    type Windows = Windows;
    type Renderer = Canvas;
    type Text = super::Font;
    fn inhibit_sleep() {}
    fn text() -> Result<super::Font, PlatformError> { Ok(super::Font) }
    fn read_graphics_file(_: &Path, _: bool, _: usize) -> io::Result<Vec<u8>> { unsupported() }
    fn local_datetime(_: u64) -> Option<[u16; 6]> { None }
    fn font_faces(_: &str) -> Vec<FontFace> { Vec::new() }
    fn font_families(_: bool) -> Vec<String> { Vec::new() }
    fn shells() -> Vec<Profile> { vec![Profile::new("local:a", "A", &CURRENT.with_borrow(Clone::clone), &[])] }
    fn spawn(req: &SpawnRequest) -> Result<Spawned, PlatformError> {
        let shell = SHELLS.lock().unwrap().iter().find(|shell| shell.command == req.command).cloned().ok_or_else(|| PlatformError::new(0, "unknown shell"))?;
        drop(shell.gate.lock().unwrap());
        let (stop, stopped) = crossbeam_channel::bounded(0);
        let wait = stopped.clone();
        let stop = Arc::new(Mutex::new(Some(stop)));
        shell.running.lock().unwrap().push(stop.clone());
        Ok(Spawned {
            pty: Box::new(Console(stop)), reader: Box::new(Quiet(stopped)),
            writer: Box::new(Record(shell)), raw: None,
            wait: Box::new(move || { let _ = wait.recv(); Some(0) }),
        })
    }
    fn child_pipe(_: io::PipeReader) -> io::Result<child_pipe::Pipe> { unsupported() }
    fn child_input(_: io::PipeWriter) -> io::Result<child_pipe::Sink> { unsupported() }
    fn file_id(_: &std::fs::File) -> io::Result<(u64, u64)> { unsupported() }
    fn spawn_task(_: &mut std::process::Command) -> io::Result<child_pipe::Task> { unsupported() }
    fn spawn_extension(_: &mut std::process::Command) -> io::Result<std::process::Child> { unsupported() }
    fn config_dir() -> Option<PathBuf> { None }
    fn home_dir() -> Option<PathBuf> { None }
    fn open(_: &str) {}
    fn open_with(_: &str, done: open_queue::Completion) { done(Ok(())); }
    fn executable_type(_: &Path) -> bool { false }
    fn ssh_command() -> Option<String> { None }
    fn process_cwd(_: u32) -> Option<String> { None }
    fn probe_children(_: &[u32]) -> io::Result<Vec<String>> { Ok(Vec::new()) }
    fn foreground_child(_: u32) -> Option<(u32, String)> { None }
    fn instance_queries(_: Arc<dyn Fn() + Send + Sync>, _: instance::QuerySink) -> Option<instance::LaunchInbox> { None }
    fn instance_query(_: &str) -> io::Result<String> { unsupported() }
    fn set_explorer_menu(_: &str, _: bool) -> bool { true }
    fn set_autostart(_: bool, _: &[&str]) -> io::Result<()> { Ok(()) }
    #[cfg(target_os = "linux")]
    fn url_scheme_registered() -> bool { false }
    fn beep() -> bool { true }
    fn can_elevate() -> bool { false }
    fn spawn_elevated(_: &SpawnRequest) -> Result<Spawned, PlatformError> { refused() }
    fn connect_host(_: &str) -> Result<(host::Reader, host::Writer), PlatformError> { refused() }
    fn pty_host_endpoint() -> io::Result<String> { unsupported() }
    fn listen_pty_host(_: &str) -> io::Result<Box<dyn host::persistent::Listener>> { unsupported() }
    fn connect_pty_host(_: &str) -> io::Result<host::persistent::Connection> { unsupported() }
    fn start_pty_host(_: &str) -> io::Result<()> { unsupported() }
    fn create_pty_host_token(path: &Path) -> io::Result<std::fs::File> { std::fs::File::create_new(path) }
    fn downloads_dir() -> Option<PathBuf> { None }
    fn secret_get(_: &str) -> Option<String> { None }
    fn secret_set(_: &str, _: &str) -> bool { false }
    fn try_secret_delete(_: &str) -> bool { false }
    fn ui_language() -> String { "en".into() }
    fn session_info() -> io::Result<aster_core::session_info::SystemInfo> { unsupported() }
    fn http_request(_: &str, _: &str, _: &[(String, String)], _: &[u8], _: &dyn Fn() -> bool) -> Result<http::Response, PlatformError> { refused() }
    fn download(_: &str, _: &mut dyn Write, _: &mut dyn FnMut(u64, Option<u64>) -> bool) -> Result<(), PlatformError> { refused() }
    fn wait_exit(_: u32, _: std::time::Duration) {}
    fn run_elevated(_: &[String]) -> Result<u32, PlatformError> { refused() }
    fn delete_at_reboot(_: &Path) {}
}
