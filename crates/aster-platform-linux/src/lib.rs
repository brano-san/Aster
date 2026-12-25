#![cfg(target_os = "linux")]

mod accessibility;
mod graphics_file;
mod poll;
mod power;
mod system_settings;
mod autostart;
mod capture;
mod child_env;
mod child_pipe;
mod system_request;
mod desktop;
mod dns;
mod explorer;
mod font_maps;
mod fonts;
mod gl;
pub mod global_shortcut;
pub mod config_lock;
mod instance;
mod keyboard_locks;
mod launcher_progress;
mod wayland_locks;
mod monitors;
mod notifications;
mod pty;
mod pty_host;
pub mod handover;
pub mod serial;
pub mod serial_ports;
mod shells;
mod session_end;
mod session_info;
mod text;
mod thunar;
mod transfer_reads;
mod update;
mod window;

pub use gl::{GlDevice, GlRenderer};
pub use text::LinuxText;
pub use window::{LinuxWaker, LinuxWindow, LinuxWindows};

use aster_core::profile::Profile;
use aster_gfx::atlas::Slot;
use aster_gfx::render::DrawList;
use aster_platform::{Platform, PlatformError, RenderError, Renderer, SpawnRequest, Spawned, Window};
use std::path::PathBuf;
use std::sync::Arc;
use winit::raw_window_handle::{HasDisplayHandle, HasWindowHandle};

pub use child_env::prepare_graphics;

pub fn open_key_file(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY).open(path)
}

pub struct Linux;

impl Platform for Linux {
    const TRAY_SUPPORTED: bool = false;
    type SleepGuard = Option<std::sync::mpsc::Sender<()>>;
    fn inhibit_sleep() -> Self::SleepGuard { power::acquire() }
    type Windows = LinuxWindows;
    type Renderer = LinuxRenderer;
    type Text = LinuxText;

    fn read_graphics_file(path: &std::path::Path, remove: bool, limit: usize) -> std::io::Result<Vec<u8>> { graphics_file::load(path, remove, limit) }

    fn text() -> Result<LinuxText, PlatformError> {
        Ok(LinuxText::new())
    }

    fn session_info() -> std::io::Result<aster_core::session_info::SystemInfo> { session_info::collect() }

    fn os_version() -> String {
        std::fs::read_to_string("/etc/os-release").ok().and_then(|text| {
            text.lines().find_map(|line| line.strip_prefix("PRETTY_NAME=")).map(|name| name.trim_matches('"').to_owned())
        }).unwrap_or_default()
    }

    fn local_datetime(epoch: u64) -> Option<[u16; 6]> {
        let epoch = epoch.try_into().ok()?;
        let mut result = std::mem::MaybeUninit::uninit();
        let local = unsafe { libc::localtime_r(&epoch, result.as_mut_ptr()).as_ref()? };
        Some([local.tm_year.checked_add(1900)?.try_into().ok()?, (local.tm_mon + 1) as u16, local.tm_mday as u16,
            local.tm_hour as u16, local.tm_min as u16, local.tm_sec as u16])
    }

    fn font_faces(family: &str) -> Vec<aster_platform::FontFace> {
        fonts::faces(family)
    }

    fn font_families(monospace: bool) -> Vec<String> {
        fonts::fonts().wait().fc.as_ref().map(|fc| fc.families(monospace)).unwrap_or_default()
    }

    fn shells() -> Vec<Profile> {
        shells::detect()
    }

    fn spawn(req: &SpawnRequest) -> Result<Spawned, PlatformError> {
        pty::spawn(req)
    }

    fn resolve_host(host: &str, port: u16) -> std::io::Result<Vec<std::net::SocketAddr>> { dns::resolve(host, port) }

    fn prepare_child(command: &mut std::process::Command) { child_env::restore(command); }
    fn prepare_relaunch(command: &mut std::process::Command) { child_env::relaunch(command); }

    fn child_pipe(reader: std::io::PipeReader) -> std::io::Result<aster_platform::child_pipe::Pipe> {
        child_pipe::open(reader)
    }

    fn child_input(writer: std::io::PipeWriter) -> std::io::Result<aster_platform::child_pipe::Sink> {
        child_pipe::sink(writer)
    }

    fn file_id(file: &std::fs::File) -> std::io::Result<(u64, u64)> {
        use std::os::unix::fs::MetadataExt;
        let meta = file.metadata()?;
        Ok((meta.dev(), meta.ino()))
    }

    fn spawn_task(command: &mut std::process::Command) -> std::io::Result<aster_platform::child_pipe::Task> {
        use std::os::unix::process::CommandExt;
        let child = Self::spawn_extension(command.process_group(0))?;
        let pid = child.id() as libc::pid_t;
        let stop_tree = Box::new(move || unsafe { libc::kill(-pid, libc::SIGKILL); });
        Ok(aster_platform::child_pipe::Task { child, stop_tree })
    }

    fn spawn_extension(command: &mut std::process::Command) -> std::io::Result<std::process::Child> {
        Self::prepare_child(command);
        command.spawn()
    }

    fn config_dir() -> Option<PathBuf> {
        let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|p| p.is_absolute()).or_else(|| Self::home_dir().map(|h| h.join(".config")))?;
        Some(base.join("aster"))
    }

    fn slept() -> std::time::Duration {
        let read = |clock| {
            let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
            (unsafe { libc::clock_gettime(clock, &mut time) } == 0).then(|| std::time::Duration::new(time.tv_sec as u64, time.tv_nsec as u32))
        };
        let awake = read(libc::CLOCK_MONOTONIC);
        read(libc::CLOCK_BOOTTIME).zip(awake).map_or(std::time::Duration::ZERO, |(total, awake)| total.saturating_sub(awake))
    }

    fn home_dir() -> Option<PathBuf> {
        std::env::var_os("HOME").map(PathBuf::from)
    }

    fn process_cwd(pid: u32) -> Option<String> {
        std::fs::read_link(format!("/proc/{pid}/cwd")).ok().map(|p| p.to_string_lossy().into_owned())
    }

    fn foreground_child(pid: u32) -> Option<(u32, String)> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let mut fields = stat.rsplit_once(')')?.1.split_whitespace();
        let shell_group: u32 = fields.nth(2)?.parse().ok()?;
        let foreground: u32 = fields.nth(2)?.parse().ok()?;
        if foreground == 0 || foreground == shell_group { return None; }
        let stat = std::fs::read_to_string(format!("/proc/{foreground}/stat")).ok()?;
        let (name, rest) = stat.split_once('(')?.1.rsplit_once(')')?;
        let parent: u32 = rest.split_whitespace().nth(1)?.parse().ok()?;
        (parent == pid).then(|| (foreground, name.to_owned()))
    }

    fn probe_children(pids: &[u32]) -> std::io::Result<Vec<String>> {
        let mut children = Vec::new();
        if pids.is_empty() { return Ok(children); }
        let parents: std::collections::HashSet<_> = pids.iter().copied().collect();
        for entry in std::fs::read_dir("/proc")? {
            let Some(child) = entry?.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else { continue };
            let stat = match std::fs::read(format!("/proc/{child}/stat")) {
                Ok(stat) => stat,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            let stat = String::from_utf8_lossy(&stat);
            let Some((name, rest)) = stat.split_once('(').and_then(|(_, r)| r.rsplit_once(')')) else { continue };
            if rest.split_whitespace().nth(1).and_then(|p| p.parse::<u32>().ok()).is_some_and(|p| parents.contains(&p)) {
                children.push(name.to_owned());
            }
        }
        Ok(children)
    }

    fn instance_queries(wake: std::sync::Arc<dyn Fn() + Send + Sync>, queries: aster_platform::instance::QuerySink) -> Option<aster_platform::instance::LaunchInbox> {
        instance::listen_queries(wake, queries)
    }

    fn instance_query(message: &str) -> std::io::Result<String> { instance::query(message) }

    fn set_explorer_menu(label: &str, enabled: bool) -> bool {
        let apply = || {
            let data = desktop::xdg_home("XDG_DATA_HOME", ".local/share")?;
            let config = desktop::xdg_home("XDG_CONFIG_HOME", ".config")?;
            let executable = if enabled { std::env::current_exe()? } else { PathBuf::new() };
            explorer::set(&data, &config, &executable, label, enabled)
        };
        match apply() {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!("file manager menu: {e}");
                false
            }
        }
    }

    fn url_scheme_registered() -> bool {
        desktop::url_scheme_registered()
    }

    fn set_url_scheme(enabled: bool) -> bool {
        desktop::set_url_scheme(enabled).is_ok()
    }

    fn update_launcher(profiles: &[String], install: Option<bool>) -> std::io::Result<bool> {
        let data = desktop::xdg_home("XDG_DATA_HOME", ".local/share")?;
        desktop::update_launcher(&data, &std::env::current_exe()?, profiles, install)
    }

    fn set_autostart(enabled: bool, args: &[&str]) -> std::io::Result<()> {
        let config = desktop::xdg_home("XDG_CONFIG_HOME", ".config")?;
        let executable = enabled.then(std::env::current_exe).transpose()?;
        autostart::set(&config, executable.as_deref().map(|path| (path, args)))
    }

    fn downloads_dir() -> Option<PathBuf> {
        let home = Self::home_dir()?;
        let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".config"));
        let listed = std::fs::read_to_string(config.join("user-dirs.dirs")).ok().and_then(|text| {
            text.lines().find_map(|l| l.trim().strip_prefix("XDG_DOWNLOAD_DIR=")).map(|v| v.trim_matches('"').replace("$HOME", &home.to_string_lossy()))
        });
        Some(listed.map(PathBuf::from).unwrap_or_else(|| home.join("Downloads")))
    }

    fn secret_get(key: &str) -> Option<String> {
        Self::secret_get_while(key, &|| true)
    }

    fn secret_get_while(key: &str, active: &dyn Fn() -> bool) -> Option<String> {
        use std::process::Stdio;
        if !active() { return None; }
        let mut child = crate::child_env::command("secret-tool").args(["lookup", "service", "aster", "account", key])
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
        let out = system_request::finish_while(&mut child, None, system_request::STORE_TIMEOUT, 1024 * 1024, active).ok()?;
        let value = String::from_utf8(out).ok()?;
        (!value.is_empty()).then_some(value)
    }

    fn secret_set(key: &str, value: &str) -> bool {
        let child = crate::child_env::command("secret-tool")
            .args(["store", &format!("--label=Aster {key}"), "service", "aster", "account", key])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        let Ok(mut child) = child else { return false };
        store_succeeded(&mut child, value)
    }

    fn try_secret_delete(key: &str) -> bool {
        system_request::run(crate::child_env::command("secret-tool").args(["clear", "service", "aster", "account", key]), false, system_request::STORE_TIMEOUT).is_ok()
    }

    fn can_elevate() -> bool {
        false
    }

    fn spawn_elevated(_req: &SpawnRequest) -> Result<Spawned, PlatformError> {
        Err(PlatformError::new(-1, "Administrator tabs are only available on Windows"))
    }

    fn connect_host(_base: &str) -> Result<(aster_platform::host::Reader, aster_platform::host::Writer), PlatformError> {
        Err(PlatformError::new(-1, "The terminal host is only available on Windows"))
    }

    fn pty_host_endpoint() -> std::io::Result<String> { pty_host::endpoint() }
    fn listen_pty_host(endpoint: &str) -> std::io::Result<Box<dyn aster_platform::host::persistent::Listener>> { pty_host::listen(endpoint) }
    fn connect_pty_host(endpoint: &str) -> std::io::Result<aster_platform::host::persistent::Connection> { pty_host::connect(endpoint) }
    fn start_pty_host(endpoint: &str) -> std::io::Result<()> { pty_host::start(endpoint) }
    fn create_pty_host_token(path: &std::path::Path) -> std::io::Result<std::fs::File> { pty_host::create_token(path) }

    fn ui_language() -> String {
        ["LC_ALL", "LC_MESSAGES", "LANG"].iter().filter_map(|v| std::env::var(v).ok()).find(|v| !v.trim().is_empty()).unwrap_or_else(|| "en".to_owned())
    }

    fn beep() -> bool {
        false
    }

    fn ssh_command() -> Option<String> {
        std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join("ssh")).find(|p| p.is_file()).map(|p| p.to_string_lossy().into_owned())
    }

    fn http_request(method: &str, url: &str, headers: &[(String, String)], body: &[u8], active: &dyn Fn() -> bool) -> Result<aster_platform::http::Response, PlatformError> {
        update::http_request(method, url, headers, body, active)
    }

    fn download(url: &str, out: &mut dyn std::io::Write, progress: &mut dyn FnMut(u64, Option<u64>) -> bool) -> Result<(), PlatformError> {
        update::download(url, out, progress)
    }

    fn wait_exit(pid: u32, limit: std::time::Duration) {
        update::wait_exit(pid, limit)
    }

    fn run_elevated(_args: &[String]) -> Result<u32, PlatformError> {
        Err(PlatformError::new(-1, "Installing with administrator rights is only available on Windows"))
    }

    fn delete_at_reboot(_path: &std::path::Path) {}

    fn open(target: &str) {
        Self::open_with(target, Box::new(|result| {
            if let Err(error) = result { tracing::warn!("cannot open resource: {error}"); }
        }));
    }

    fn open_with(target: &str, done: aster_platform::open_queue::Completion) {
        use std::process::Stdio;
        if target.is_empty() || target.contains('\0') { return done(Err(std::io::ErrorKind::InvalidInput.into())); }
        let path = target.to_owned();
        aster_platform::open_queue::launch(move || {
            crate::child_env::command("xdg-open").arg(path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map(Some)
        }, done);
    }

    fn executable_type(path: &std::path::Path) -> bool {
        path.file_name().and_then(std::ffi::OsStr::to_str).and_then(|name| name.rsplit_once('.'))
            .is_some_and(|(_, extension)| ["desktop", "appimage", "jar", "jnlp", "exe", "msi", "com", "bat", "cmd", "lnk"].iter().any(|known| extension.eq_ignore_ascii_case(known)))
    }
}

pub struct LinuxRenderer {
    gl: GlRenderer,
    exposed: std::rc::Rc<std::cell::Cell<bool>>,
    window: Arc<dyn winit::window::Window>,
}

fn handle_error(e: impl std::fmt::Display) -> PlatformError {
    PlatformError::new(-1, format!("window handle: {e}"))
}

impl Renderer for LinuxRenderer {
    type Window = LinuxWindow;
    type Device = GlDevice;

    fn device(software: bool) -> Result<GlDevice, PlatformError> {
        let display = window::display().ok_or_else(|| PlatformError::new(-1, "no display connection"))?;
        let device = GlDevice::new(display.display_handle().map_err(handle_error)?.as_raw())?;
        if software && !device.software {
            tracing::warn!("software rendering was requested but the driver ignored it");
        }
        Ok(device)
    }

    fn device_lost(device: &GlDevice) -> bool {
        device.lost()
    }

    fn new(device: &GlDevice, window: &LinuxWindow, atlas_size: u32) -> Result<Self, PlatformError> {
        let raw = window.winit().clone();
        let gl = GlRenderer::new(device, raw.window_handle().map_err(handle_error)?.as_raw(), window.size(), atlas_size)?;
        if let Err(e) = gl.set_swap_interval(if window.is_wayland() { 0 } else { 1 }) {
            tracing::warn!("swap interval: {e:?}");
        }
        Ok(Self { gl, window: raw, exposed: window.exposed.clone() })
    }

    fn resize(&mut self, width: u32, height: u32) {
        self.gl.resize(width, height);
    }

    fn upload(&mut self, slot: Slot, rgba: &[u8]) {
        self.gl.upload(slot, rgba);
    }

    fn render(&mut self, list: &DrawList) -> Result<(), RenderError> {
        self.gl.render_with(list, self.exposed.replace(false), || self.window.pre_present_notify())
    }
}

fn store_succeeded(child: &mut std::process::Child, value: &str) -> bool {
    system_request::finish(child, Some(value.as_bytes()), system_request::STORE_TIMEOUT).is_ok()
}

#[cfg(test)]
#[path = "../../aster-platform/test/prerequisite.rs"]
mod prerequisite;
#[cfg(test)]
#[path = "../test/lib.rs"]
mod tests;
