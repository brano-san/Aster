#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod archive_reveal;
mod background;
mod export_file;
mod file_viewer;
mod file_finder;
mod cli;
mod cli_control;
mod crash;
use aster_platform::byte_credit;
mod command_history;
mod command_output;
mod project_commands;
mod config_file;
mod config_watch;
mod desktop;
mod edit_open;
mod extension_actions;
mod extension_package;
mod extension_process;
mod extension_grants;
mod https_sync;
mod extension_output;
mod diagnostics;
mod doctor;
mod foreground_probe;
mod git_command;
mod git_info;
mod latest;
mod executable_names;
mod containers;
mod environment_set;
mod process_output;
mod process_folder;
mod git_diff;
mod profile_files;
mod profile_sources;
mod scheme_files;
mod extensions;
mod handler;
mod launch_queue;
mod graphics_device;
mod log;
mod login_writer;
mod local_spawn;
mod net;
mod output_path;
mod paste_image;
mod terminal_import;
mod transfer_order;
mod transfer_source;
mod pty_host;
mod pty_read;
mod quake;
mod remote;
mod remote_reads;
mod render_state;
mod search_queue;
mod secrets;
mod system_reads;
mod serial;
mod session;
mod session_log;
mod restart;
mod session_store;
mod store_routes;
mod session_writer;
mod settings_merge;
mod session_output;
mod shell_integration;
mod ssh_profiles;
mod stream;
mod sync;
mod update;
mod update_files;
mod update_metadata;
mod url_scheme;
mod window_requests;
mod worker;
#[cfg(test)]
#[path = "../../aster-platform/test/prerequisite.rs"]
mod prerequisite;
#[cfg(test)]
#[path = "../test/test_dir.rs"]
mod test_dir;
mod zmodem;

use aster_core::config::{Config, SchemeMode};
use aster_platform::{Placement, Platform, Waker, WindowOptions, WindowSystem};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
#[cfg(windows)]
use aster_platform_windows::Windows as Native;
#[cfg(target_os = "linux")]
use aster_platform_linux::Linux as Native;

fn choose_config_dir(executable: Option<&Path>, fallback: impl FnOnce() -> Option<PathBuf>) -> Option<PathBuf> {
    executable.and_then(Path::parent).map(|dir| dir.join("data")).filter(|dir| dir.is_dir()).or_else(fallback)
}

fn config_dir<P: Platform>() -> Option<&'static Path> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| choose_config_dir(std::env::current_exe().ok().as_deref(), P::config_dir)).as_deref()
}

pub fn config_path<P: Platform>() -> Option<PathBuf> {
    config_dir::<P>().map(|d| d.join("config.toml"))
}

#[derive(Default)]
struct StartupConfig {
    config: Config,
    encrypted: bool,
    created: bool,
    error: Option<String>,
}

fn load_config(path: &Path) -> StartupConfig {
    let mut loaded = StartupConfig::default();
    match config_file::read_initial(path) {
        Ok((text, _)) if aster_vault::config::is_encrypted(&text) => loaded.encrypted = true,
        Ok((text, created)) => {
            loaded.created = created;
            match config_file::parse_at(path, &text) {
                Ok(config) => {
                    loaded.config = config;
                    loaded.config.vault.encrypt_config = false;
                }
                Err(error) => loaded.error = Some(error),
            }
        }
        Err(error) => loaded.error = Some(error.to_string()),
    }
    if let Some(error) = &loaded.error {
        tracing::error!("{}: {error}", path.display());
        loaded.config.terminal.remember_closed_tabs = true;
    }
    loaded
}

pub fn state_path<P: Platform>() -> Option<PathBuf> {
    config_dir::<P>().map(|d| d.join("window.state"))
}

pub fn parse_placement(text: &str) -> Option<Placement> {
    let v: Vec<i32> = text.split_whitespace().filter_map(|n| n.parse().ok()).collect();
    match v.as_slice() {
        [x, y, width, height, maximized] => Some(Placement { x: *x, y: *y, width: *width, height: *height, maximized: *maximized != 0 }),
        _ => None,
    }
}

pub fn format_placement(p: &Placement) -> String {
    format!("{} {} {} {} {}", p.x, p.y, p.width, p.height, u8::from(p.maximized))
}

fn startup_placement(saved: Option<Placement>, remember: bool, encrypted: bool) -> (Option<Placement>, Option<Placement>) {
    let valid = saved.filter(|p| p.width > 100 && p.height > 100 && p.x.checked_add(p.width).is_some() && p.y.checked_add(p.height).is_some());
    if encrypted { (None, valid) } else if remember { (valid, None) } else { (None, None) }
}

pub fn log_path<P: Platform>() -> Option<PathBuf> {
    config_dir::<P>().map(|d| d.join("aster.log"))
}

fn starts_hidden(config: &Config, command: &cli::Command) -> bool {
    *command == cli::Command::Hidden && background_mode(config)
}

fn background_mode(config: &Config) -> bool {
    config.appearance.tray || config.appearance.dock != aster_core::config::Dock::Off
}

fn forward_request(request: &cli::Request, print_id: bool, query: impl FnOnce(&str) -> std::io::Result<String> + Send + 'static, print: impl FnOnce(&str)) -> std::io::Result<bool> {
    let deadline = cli::now_ms().saturating_add(2000);
    let launch = cli::Query::Forward { request: request.clone(), print_id, deadline };
    let Ok(message) = serde_json::to_string(&launch) else { return Ok(false) };
    let (tx, rx) = std::sync::mpsc::channel();
    let worker = std::thread::Builder::new().name("aster-forward".into()).spawn(move || {
        let _ = tx.send(query(&message));
    });
    if worker.is_err() { return Ok(false); }
    let result = match rx.recv_timeout(std::time::Duration::from_millis(2500)) {
        Ok(Ok(result)) => result,
        Ok(Err(error)) if error.get_ref().is_some_and(|e| e.is::<aster_platform::instance::Rejected>()) => return Err(error),
        Ok(Err(error)) if matches!(error.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused) => return Ok(false),
        Ok(Err(error)) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            tracing::warn!("instance endpoint belongs to another owner, starting without forwarding: {error}");
            return Ok(false);
        }
        _ => return Err(std::io::Error::other("Launch result unknown. Check the existing window before retrying.")),
    };
    if print_id && !result.is_empty() { print(&result); }
    Ok(true)
}

fn claim_instance<T>(request: &cli::Request, print_id: bool, listen: impl Fn() -> Option<T>, query: impl Fn(&str) -> std::io::Result<String> + Clone + Send + 'static,
    print: impl Fn(&str), pause: impl Fn(std::time::Duration)) -> std::io::Result<Option<Option<T>>> {
    use aster_platform::instance::{Closing, Rejected};
    let closing = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    for _ in 0..300 {
        let (query, seen) = (query.clone(), closing.clone());
        let ask = move |message: &str| query(message).map_err(|error| {
            let is_closing = error.get_ref().is_some_and(|e| e.is::<Closing>());
            let exited = !error.get_ref().is_some_and(|e| e.is::<Rejected>())
                && !matches!(error.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::PermissionDenied);
            if error.kind() == std::io::ErrorKind::PermissionDenied { seen.store(false, std::sync::atomic::Ordering::Release); }
            if is_closing || exited && seen.load(std::sync::atomic::Ordering::Acquire) {
                seen.store(true, std::sync::atomic::Ordering::Release);
                return std::io::ErrorKind::ConnectionRefused.into();
            }
            error
        });
        if forward_request(request, print_id, ask, &print)? { return Ok(None); }
        let requests = listen();
        if requests.is_some() || !closing.load(std::sync::atomic::Ordering::Acquire) { return Ok(Some(requests)); }
        pause(std::time::Duration::from_millis(50));
    }
    tracing::warn!("the closing instance still holds the endpoint, starting without it");
    Ok(Some(None))
}

fn run<P: Platform>(request: cli::Request, print_id: bool) -> Result<(), aster_platform::PlatformError> {
    #[cfg(target_os = "linux")]
    {
        let software = config_path::<P>().and_then(|path| {
            let text = std::fs::read_to_string(&path).ok()?;
            config_file::parse_at(&path, &text).ok()
        }).is_some_and(|config| config.appearance.software_rendering);
        aster_platform_linux::prepare_graphics(software);
    }
    let (log, diagnostics) = diagnostics::start(log_path::<P>())
        .inspect_err(|error| write_cli(std::io::stderr().lock(), &format!("diagnostic worker: {error}")))
        .map_err(|error| aster_platform::PlatformError::new(0, format!("diagnostic worker: {error}")))?;
    tracing_subscriber::fmt().with_ansi(false).with_writer(move || log.clone()).with_max_level(tracing::Level::INFO).init();
    diagnostics.finish(run_window::<P>(request, print_id))
}

fn run_window<P: Platform>(mut request: cli::Request, print_id: bool) -> Result<(), aster_platform::PlatformError> {
    tracing::info!("Aster {} on {} {}", env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH);
    let system_language = P::ui_language();
    aster_core::i18n::set_language(aster_core::i18n::resolve("auto", &system_language));
    update::on_start::<P>();
    aster_ssh::client::set_spawn_lock(|spawn| aster_platform::spawn_lock::shared(spawn));
    let windows = P::Windows::new()?;
    let waker = windows.waker();
    let alone = (std::env::var_os("ASTER_CAPTURE").is_some() && std::env::var_os("ASTER_INSTANCE").is_none()) || safe_mode();
    let delegated = matches!(request.command, cli::Command::DelegatedConsole { .. });
    let wake = waker.clone();
    let (query_tx, query_rx) = std::sync::mpsc::channel();
    let listen = || {
        let wake = wake.clone();
        P::instance_queries(std::sync::Arc::new(move || wake.wake()), aster_platform::instance::QuerySink { sender: query_tx.clone(), is_launch: cli::pending_launch })
    };
    let mut requests = if alone { None } else { listen() };
    if !alone && !delegated && requests.is_none() {
        match claim_instance(&request, print_id, listen, P::instance_query, say, std::thread::sleep) {
            Ok(None) => return Ok(()),
            Ok(Some(claimed)) => requests = claimed,
            Err(error) => {
                #[cfg(windows)]
                aster_platform_windows::attach_console();
                write_cli(std::io::stderr().lock(), &error.to_string());
                return Err(aster_platform::PlatformError::new(0, error.to_string()));
            }
        }
    }
    let wake = waker.clone();
    let delegated_requests = if alone { None } else { P::delegated_instance_listen(std::sync::Arc::new(move || wake.wake())) };
    if !alone && delegated && delegated_requests.is_none() && P::delegated_instance_send(&request.encode()) {
        return Ok(());
    }
    if let Some(dir) = config_dir::<P>() {
        if let Err(error) = worker::spawn("aster-stale-files", move || {
            if let Err(error) = aster_platform::atomic_file::remove_stale(dir, &["config", "session", "history", "sync-state", "sync-pending"], std::time::SystemTime::now()) {
                tracing::warn!("temporary files not checked: {error}");
            }
        }) { tracing::warn!("temporary files not checked: {error}"); }
    }
    let notice = config_dir::<P>().and_then(|dir| crash::begin(dir, P::create_pty_host_token).map_err(|e| tracing::warn!("crash reports: {e}")).ok()).unwrap_or_default();
    let offer_safe_mode = notice.offer_safe_mode && !safe_mode();
    let extension_startup = crash::ExtensionStartup::new(safe_mode(), offer_safe_mode);
    let StartupConfig { config, encrypted, created: first_run, error: config_error } = config_path::<P>().map(|path| load_config(&path)).unwrap_or_default();
    aster_core::i18n::set_language(aster_core::i18n::resolve(&config.appearance.language, &system_language));
    let hidden = !offer_safe_mode && !encrypted && starts_hidden(&config, &request.command) && std::env::var_os("ASTER_CAPTURE").is_none() && (cfg!(windows) || requests.is_some());
    if !hidden && request.command == cli::Command::Hidden {
        request.command = cli::Command::Window;
    }
    let dark = config.appearance.color_scheme_mode != SchemeMode::Light;
    let frame = config.appearance.window_frame;
    let state_path = state_path::<P>();
    let saved = state_path.as_ref().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| parse_placement(&t));
    let (placement, locked) = startup_placement(saved, config.window.remember_geometry, encrypted);
    let (mut handler, (vault_worker, extensions, local_worker, history_worker, publication, paste_shutdown)) = handler::Handler::<P>::new(config_dir::<P>(), config, waker, encrypted, first_run, extension_startup, remove_old_copies)
        .map_err(|e| aster_platform::PlatformError::new(0, format!("vault worker: {e}")))?;
    if let Some(error) = config_error { handler.report_config_error(error); }
    let pending_placement = handler.pending_placement.clone();
    handler.locked_placement = locked;
    handler.crash = Some(crash::Notice { report: notice.report, offer_safe_mode });
    handler.set_queries(query_rx);
    handler.set_instance(requests, delegated_requests, (!hidden || cfg!(windows)).then_some(request));
    let result = windows.run(WindowOptions { frame, title: "Aster".into(), placement, dark, visible: !hidden }, handler);
    paste_shutdown.finish();
    if let Some(done) = publication.close() { let _ = done.recv(); }
    if let (Some(path), Some(saved)) = (state_path, *pending_placement.lock().unwrap()) {
        if let Err(error) = std::fs::write(path, format_placement(&saved)) { tracing::warn!("window geometry: {error}"); }
    }
    session_log::shutdown();
    if history_worker.join().is_err() { tracing::error!("command history worker stopped unexpectedly"); }
    local_worker.finish();
    drop(extensions);
    drop(vault_worker);
    update::relaunch_if_requested::<P>();
    result
}

fn remove_old_copies() {
    paste_image::cleanup();
    if let Err(error) = aster_ssh::edit_copies::remove_old(&aster_ssh::edit_copies::directory(), std::time::SystemTime::now()) {
        tracing::warn!("edit copy cleanup: {error}");
    }
}

fn write_cli(mut output: impl std::io::Write, text: &str) {
    let _ = if text.ends_with('\n') { output.write_all(text.as_bytes()) } else { writeln!(output, "{text}") };
}

#[cfg(test)]
use tests::say;

#[cfg(not(test))]
fn say(text: &str) {
    #[cfg(windows)]
    aster_platform_windows::attach_console();
    write_cli(std::io::stdout().lock(), text);
}

fn host<P: Platform>(base: &str, token: &str) -> i32 {
    tracing_subscriber::fmt().with_writer(std::io::stderr).with_max_level(tracing::Level::INFO).init();
    match P::connect_host(base) {
        Ok((reader, writer)) => match aster_platform::host::serve(reader, writer, token, &|req| P::spawn(req)) {
            Ok(()) => 0,
            Err(e) => {
                tracing::error!("terminal host: {e}");
                1
            }
        },
        Err(e) => {
            tracing::error!("terminal host: {e}");
            1
        }
    }
}

static SAFE_MODE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn safe_mode() -> bool {
    SAFE_MODE.load(std::sync::atomic::Ordering::Relaxed)
}

fn take_safe_mode(args: &mut Vec<String>) -> bool {
    if args.first().is_some_and(|arg| arg == "--safe-mode") {
        args.remove(0);
        return true;
    }
    false
}

fn main() {
    let mut args = cli::arguments(std::env::args_os()).unwrap_or_else(|message| {
        say(message);
        std::process::exit(2);
    });
    if take_safe_mode(&mut args) {
        SAFE_MODE.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    #[cfg(windows)]
    if args.first().is_some_and(|arg| arg == aster_platform_windows::defterm::SERVER_ARG) {
        use aster_platform_windows::{defterm, Windows};
        let log = log::open(log_path::<Windows>().as_deref());
        tracing_subscriber::fmt().with_ansi(false).with_writer(move || log.clone()).init();
        if let Err(error) = defterm::run_server() {
            tracing::error!("terminal delegation: {error}");
            std::process::exit(1);
        }
        return;
    }
    if args.first().is_some_and(|s| s == "--pty-host-protocol") {
        write_cli(std::io::stdout().lock(), &aster_platform::host::PROTOCOL_VERSION.to_string());
        return;
    }
    if let (Some("--pty-host"), Some(endpoint)) = (args.first().map(String::as_str), args.get(1)) {
        #[cfg(windows)]
        let code = pty_host::run::<aster_platform_windows::Windows>(endpoint, &args[2..]);
        #[cfg(target_os = "linux")]
        let code = pty_host::run::<aster_platform_linux::Linux>(endpoint, &args[2..]);
        std::process::exit(code);
    }
    if let (Some("--host"), Some(base), Some(token)) = (args.first().map(String::as_str), args.get(1), args.get(2)) {
        #[cfg(windows)]
        let code = host::<aster_platform_windows::Windows>(base, token);
        #[cfg(target_os = "linux")]
        let code = host::<aster_platform_linux::Linux>(base, token);
        std::process::exit(code);
    }
    if args.first().map(String::as_str) == Some(update::INSTALL_ELEVATED) {
        #[cfg(windows)]
        let code = update::install_from_command_line::<aster_platform_windows::Windows>(args.get(1), args.get(2));
        #[cfg(target_os = "linux")]
        let code = update::install_from_command_line::<aster_platform_linux::Linux>(args.get(1), args.get(2));
        std::process::exit(code);
    }
    #[cfg(windows)]
    if let Ok(exe) = std::env::current_exe() {
        if let Some(action) = aster_platform_windows::installer::parse(&args, Some(&exe)) {
            use aster_platform_windows::Windows;
            let config = config_path::<Windows>().and_then(|path| std::fs::read_to_string(path).ok()).and_then(|text| Config::parse(&text).ok());
            let language = config.as_ref().map_or("auto", |config| config.appearance.language.as_str());
            aster_core::i18n::set_language(aster_core::i18n::resolve(language, &Windows::ui_language()));
            let Ok(action) = action else {
                say(aster_core::installation::usage());
                std::process::exit(2);
            };
            std::process::exit(aster_platform_windows::installer::run(action, &exe, env!("CARGO_PKG_VERSION"), pty_host::close_for_uninstall::<Windows>, update::setup_lock));
        }
    }
    let cwd = std::env::current_dir().ok();
    let (command, print_id) = match cli::parse(&args, cwd.as_deref()) {
        cli::Parsed::Request(command) => (command, false),
        cli::Parsed::PrintId(command) => (command, true),
        cli::Parsed::Query(query) => {
            let message = serde_json::to_string(&query).expect("serializable instance query");
            #[cfg(windows)]
            let reply = aster_platform_windows::Windows::instance_query(&message);
            #[cfg(target_os = "linux")]
            let reply = aster_platform_linux::Linux::instance_query(&message);
            #[cfg(windows)]
            aster_platform_windows::attach_console();
            match reply {
                Ok(text) => { if !text.is_empty() { write_cli(std::io::stdout().lock(), &text); } }
                Err(error) => { write_cli(std::io::stderr().lock(), &error.to_string()); std::process::exit(1); }
            }
            return;
        }
        cli::Parsed::ReplayFixture(path) => {
            match session::verify_fixture_file(std::path::Path::new(&path)) {
                Ok(()) => say("Terminal fixture verified with all four chunking strategies."),
                Err(error) => {
                    let clean: String = error.to_string().chars().filter(|c| !c.is_control()).collect();
                    say(&format!("Cannot verify terminal fixture: {clean}"));
                    std::process::exit(1);
                }
            }
            return;
        }
        cli::Parsed::Version => {
            say(&format!("Aster {}", env!("CARGO_PKG_VERSION")));
            return;
        }
        cli::Parsed::Doctor => {
            #[cfg(windows)]
            let (report, code) = doctor::report::<aster_platform_windows::Windows>();
            #[cfg(target_os = "linux")]
            let (report, code) = doctor::report::<aster_platform_linux::Linux>();
            say(report.trim_end());
            std::process::exit(code);
        }
        cli::Parsed::Help => {
            say(cli::USAGE);
            return;
        }
        cli::Parsed::Error(message) => {
            say(&format!("{message}\n\n{}", cli::USAGE));
            std::process::exit(2);
        }
    };
    let request = cli::Request { cwd: cwd.map(|d| d.to_string_lossy().into_owned()), command };
    #[cfg(windows)]
    let result = run::<aster_platform_windows::Windows>(request, print_id);
    #[cfg(target_os = "linux")]
    let result = run::<aster_platform_linux::Linux>(request, print_id);
    if result.is_err() { std::process::exit(1); }
}

#[cfg(test)]
#[path = "../test/main.rs"]
mod tests;
