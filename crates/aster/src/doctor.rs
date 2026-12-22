use aster_core::config::Config;
use aster_core::profile::Profile;
use aster_platform::Platform;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Ok,
    Warn,
    Fail,
}

impl Status {
    fn word(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Warn => "warn",
            Self::Fail => "fail",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    pub section: &'static str,
    pub name: String,
    pub status: Status,
    pub detail: String,
}

fn check(section: &'static str, name: impl Into<String>, status: Status, detail: impl Into<String>) -> Check {
    Check { section, name: name.into(), status, detail: detail.into() }
}

pub fn redact(text: &str, home: Option<&Path>) -> String {
    let Some(home) = home.and_then(Path::to_str).filter(|home| home.len() > 1) else { return text.to_owned() };
    let home = home.trim_end_matches(['/', '\\']);
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = find_path_prefix(rest, home) {
        out.push_str(&rest[..at]);
        out.push('~');
        rest = &rest[at + home.len()..];
    }
    out.push_str(rest);
    out
}

fn find_path_prefix(text: &str, home: &str) -> Option<usize> {
    if home.is_empty() { return None; }
    let lower = text.to_ascii_lowercase();
    let needle = home.to_ascii_lowercase();
    let mut from = 0;
    while let Some(found) = lower[from..].find(&needle).map(|i| i + from) {
        let end = found + needle.len();
        if text[end..].chars().next().is_none_or(|c| matches!(c, '/' | '\\') || !c.is_alphanumeric()) {
            return Some(found);
        }
        from = end;
    }
    None
}

pub fn format(checks: &[Check], home: Option<&Path>) -> String {
    let mut out = format!("Aster {} diagnostics\n", env!("CARGO_PKG_VERSION"));
    let mut section = "";
    for item in checks {
        if item.section != section {
            section = item.section;
            out.push_str(&format!("\n[{section}]\n"));
        }
        let detail = redact(&item.detail.replace(['\r', '\n'], " "), home);
        out.push_str(&format!("{:<5} {}: {}\n", item.status.word(), item.name, detail));
    }
    out
}

pub fn exit_code(checks: &[Check]) -> i32 {
    i32::from(checks.iter().any(|item| item.status == Status::Fail))
}

pub fn config_checks(path: Option<&Path>, text: Option<std::io::Result<String>>) -> (Vec<Check>, Config) {
    let mut out = Vec::new();
    let Some(path) = path else {
        out.push(check("config", "file", Status::Fail, "no config folder could be determined"));
        return (out, Config::default());
    };
    let config = match text {
        None => {
            out.push(check("config", "file", Status::Ok, format!("{} (not created yet, defaults in use)", path.display())));
            Config::default()
        }
        Some(Err(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            out.push(check("config", "file", Status::Ok, format!("{} (not created yet, defaults in use)", path.display())));
            Config::default()
        }
        Some(Err(error)) => {
            out.push(check("config", "file", Status::Fail, format!("{}: {error}", path.display())));
            Config::default()
        }
        Some(Ok(text)) if aster_vault::config::is_encrypted(&text) => {
            out.push(check("config", "file", Status::Ok, format!("{} (encrypted, contents not checked)", path.display())));
            Config::default()
        }
        Some(Ok(text)) => match crate::config_file::parse_at(path, &text) {
            Ok(config) => {
                out.push(check("config", "file", Status::Ok, path.display().to_string()));
                let written = text.lines().find_map(|line| line.trim().strip_prefix("version").map(str::trim).and_then(|rest| rest.strip_prefix('=')).and_then(|v| v.trim().parse::<u32>().ok()));
                let current = aster_core::config::SCHEMA_VERSION;
                let (status, detail) = match written {
                    _ if config.read_only() => (Status::Warn, format!("{} is newer than this Aster ({current}); settings are read-only", config.version)),
                    Some(version) if version < current => (Status::Ok, format!("{version}, migrates to {current} on the next save")),
                    Some(version) => (Status::Ok, version.to_string()),
                    None => (Status::Ok, format!("not written, treated as {current}")),
                };
                out.push(check("config", "schema version", status, detail));
                config
            }
            Err(error) => {
                out.push(check("config", "file", Status::Fail, format!("{}: {error}", path.display())));
                Config::default()
            }
        },
    };
    for (profile, settings) in (config.logging != Default::default()).then(|| ("default", config.logging.clone())).into_iter().chain(config.profiles.iter()
        .filter(|p| !p.logging.empty()).map(|p| (p.name.as_str(), aster_core::profile::effective(p, &config).logging.resolve(&config.logging)))) {
        let detail = crate::session_log::file_name(&settings.file_name, profile, "host", 0, 0)
            .and_then(|_| crate::session_log::directory(&settings, path.parent()))
            .and_then(|dir| if dir.ancestors().find(|p| p.exists()).is_some_and(|p| !p.is_dir()) {
                Err(std::io::Error::other("path contains a non-directory"))
            } else { Ok(dir) });
        match detail {
            Ok(dir) => out.push(check("config", format!("session log ({profile})"), Status::Ok, dir.display().to_string())),
            Err(error) => out.push(check("config", format!("session log ({profile})"), Status::Warn, error.to_string())),
        }
    }
    (out, config)
}

pub fn renderer_check(log: Option<&str>) -> Check {
    let backend = if cfg!(windows) { "Direct3D 11" } else { "OpenGL ES 3 through EGL" };
    let last = log.and_then(|log| log.lines().rev().find(|line| line.contains("renderer ready")));
    match last {
        Some(line) if line.contains("requested_software=true") && (line.contains("warp=true") || line.contains(" software=true")) => check("rendering", "backend", Status::Ok, format!("{backend}; the last run used software rendering by request")),
        Some(line) if line.contains("warp=true") || line.contains(" software=true") => check("rendering", "backend", Status::Warn, format!("{backend}; the last run fell back to software rendering")),
        Some(line) if line.contains("requested_software=true") && line.contains("software=false") => check("rendering", "backend", Status::Warn, format!("{backend}; software rendering was requested but the driver ignored it")),
        Some(_) => check("rendering", "backend", Status::Ok, format!("{backend}; the last run used the GPU")),
        None => check("rendering", "backend", Status::Ok, format!("{backend}; no run recorded in the log yet")),
    }
}

fn integration(profile: &Profile, enabled: bool) -> &'static str {
    let file = profile.command.rsplit(['/', '\\']).next().unwrap_or_default().to_ascii_lowercase();
    let name = file.strip_suffix(".exe").unwrap_or(&file);
    match name {
        "bash" | "zsh" | "fish" | "pwsh" | "powershell" if !enabled => "shell integration disabled",
        "bash" | "zsh" | "fish" | "pwsh" | "powershell" => "shell integration marks",
        "cmd" => "folder reported through PROMPT",
        "wsl" => "marks need shell integration inside the distribution",
        _ => "no shell integration",
    }
}

pub fn shell_checks(profiles: &[Profile], config: &Config) -> Vec<Check> {
    if profiles.is_empty() {
        return vec![check("shells", "detected", Status::Warn, "no local shells were found")];
    }
    profiles.iter().map(|profile| {
        if let Some(layout) = &profile.layout {
            let missing = layout.invalid_profile(profiles);
            return check("layouts", profile.name.clone(), if missing.is_some() { Status::Warn } else { Status::Ok },
                missing.map_or_else(|| "pane profiles available".into(), |id| format!("missing pane profile {id}")));
        }
        let command = std::iter::once(profile.command.as_str()).chain(profile.args.iter().map(|arg| if arg.chars().count() > 64 { "…" } else { arg.as_str() })).collect::<Vec<_>>().join(" ");
        let enabled = aster_core::profile::effective(profile, config).shell_integration.unwrap_or(config.terminal.shell_integration);
        check("shells", profile.name.clone(), Status::Ok, format!("{command} · {}", integration(profile, enabled)))
    }).collect()
}

pub fn font_check(config: &Config, families: &[String]) -> Check {
    let font = config.terminal.font.trim();
    let generic = matches!(font.to_ascii_lowercase().as_str(), "monospace" | "mono");
    if generic || families.iter().any(|family| family.eq_ignore_ascii_case(font)) {
        check("fonts", "terminal font", Status::Ok, font)
    } else {
        check("fonts", "terminal font", Status::Warn, format!("{font} is not installed; a fallback font is used"))
    }
}

pub fn extension_check(root: Option<&Path>, disabled: &[String]) -> Check {
    let installed = root.and_then(|root| std::fs::read_dir(root).ok()).map_or(0, |dirs| {
        dirs.filter_map(Result::ok).filter(|dir| dir.file_type().is_ok_and(|kind| kind.is_dir())).count()
    });
    check("extensions", "installed", Status::Ok, format!("{installed} installed, {} disabled", disabled.len().min(installed)))
}

#[cfg(any(test, windows))]
fn console_images(backend: Option<&str>) -> Check {
    let (status, local) = match backend {
        Some("bundled") => (Status::Ok, "The bundled console passes Sixel and APC in local console sessions."),
        Some("system") => (Status::Ok, "System ConPTY filters Sixel and APC in local console sessions."),
        _ => (Status::Warn, "Local console image support could not be determined."),
    };
    check("rendering", "local console images", status, format!("{local} SSH, Telnet, TCP and serial sessions receive both protocols directly."))
}

pub fn collect<P: Platform>() -> Vec<Check> {
    let mut out = vec![
        check("system", "version", Status::Ok, format!("Aster {}", env!("CARGO_PKG_VERSION"))),
        check("system", "os", Status::Ok, format!("{} {} {}", std::env::consts::OS, P::os_version(), std::env::consts::ARCH).replace("  ", " ")),
    ];
    #[cfg(target_os = "linux")]
    if !aster_platform_linux::global_shortcut::available() {
        out.push(check("system", "global shortcut", Status::Warn, "Bind aster action toggle-window in the desktop settings"));
    }
    let path = crate::config_path::<P>();
    let portable = std::env::current_exe().ok().and_then(|exe| exe.parent().map(|dir| dir.join("data"))).is_some_and(|dir| dir.is_dir());
    out.push(check("system", "portable", Status::Ok, if portable { "yes, data folder next to the executable" } else { "no" }));
    let text = path.as_deref().filter(|path| path.exists()).map(std::fs::read_to_string);
    let (config_checks, config) = config_checks(path.as_deref(), text);
    out.extend(config_checks);
    #[cfg(windows)]
    let backend = aster_platform_windows::console_backend(config.terminal.bundled_console);
    #[cfg(windows)]
    match &backend {
        Ok(which) => out.push(check("system", "pseudo-console", Status::Ok, *which)),
        Err(error) => out.push(check("system", "pseudo-console", Status::Fail, error.to_string())),
    }
    if let Ok(dir) = std::env::current_dir() {
        let request = aster_core::project_commands::Request { cwd: dir.to_str().map(str::to_owned), pid: None, fallback: None, grant: None };
        match crate::project_commands::load::<P>(request) {
            Ok(Some(catalog)) => out.push(check("config", "project commands", Status::Ok, format!("{} commands, trusted: {}", catalog.commands.len(), catalog.trusted))),
            Err(error) => out.push(check("config", "project commands", Status::Warn, error)),
            Ok(None) => {}
        }
    }
    if config.sync.backend == aster_core::sync::Backend::Https {
        let result = aster_platform::http::validate("GET", config.sync.url.trim(), &[], &[]);
        out.push(check("config", "HTTPS sync", if result.is_ok() { Status::Ok } else { Status::Warn }, if result.is_ok() { "HTTPS endpoint configured" } else { "Invalid HTTPS endpoint" }));
    }
    for warning in config.hotkeys.reporting_warnings() { out.push(check("config", "shortcuts", Status::Warn, warning)); }
    for pattern in config.invalid_quick_select_patterns() {
        out.push(check("config", "quick select", Status::Warn, format!("Invalid quick select pattern: {pattern}")));
    }
    for (index, rule) in config.tab_rules.iter().enumerate() {
        let detail = rule.error().unwrap_or("valid");
        out.push(check("config", format!("tab rule {}", index + 1), if detail == "valid" { Status::Ok } else { Status::Warn }, detail));
    }
    if !config.privacy.secret_patterns.is_empty() {
        let (_, invalid) = aster_core::secret_mask::Patterns::compile(&config.privacy.secret_patterns);
        for index in invalid {
            out.push(check("config", "secret patterns", Status::Warn, format!("Invalid privacy.secret-patterns entry {}", index + 1)));
        }
    }
    for set in &config.env_sets {
        out.push(check("config", format!("environment set {}", set.name), if set.valid() { Status::Ok } else { Status::Warn }, if set.valid() { "valid" } else { "invalid name or value source" }));
    }
    for item in &config.macros {
        for error in item.wait_errors() { out.push(check("config", format!("macro {}", item.name), Status::Warn, error)); }
    }
    for error in config.highlight_errors() {
        out.push(check("config", "highlights", Status::Warn, error));
    }
    if let Some(dir) = path.as_deref().and_then(Path::parent) {
        out.push(check("config", "data folder", Status::Ok, dir.display().to_string()));
    }
    let log_path = crate::log_path::<P>();
    let log = log_path.as_deref().and_then(|path| std::fs::read_to_string(path).ok());
    if let Some(path) = &log_path {
        out.push(check("config", "log", Status::Ok, path.display().to_string()));
    }
    for profile in config.profiles.iter().filter(|p| p.kind() == aster_core::profile::ProfileKind::Ssh) {
        let options = aster_core::profile::effective(profile, &config).ssh_options.unwrap_or_default();
        if options.files_only == Some(true) {
            let conflict = options.remote_session == Some(true) || options.x11 == Some(true);
            out.push(check("ssh", format!("{}: SFTP", profile.name), if conflict { Status::Warn } else { Status::Ok },
                if conflict { "shell session and X11 settings are ignored in files-only mode" } else { "files only, native connection" }));
        }
    }
    if config.builtin_profiles.show && config.builtin_profiles.containers {
        out.push(check("profiles", "containers", Status::Ok, if crate::containers::available() { "runtime on PATH" } else { "no runtime on PATH" }));
    }
    let remote_sessions = config.profiles.iter().any(|p| p.ssh_options.as_ref().and_then(|o| o.remote_session) == Some(true));
    let control = config.terminal.multiplexer_integration;
    out.push(check("terminal","multiplexer control mode",if !control && remote_sessions { Status::Warn } else { Status::Ok },
        if control { "enabled" } else if remote_sessions { "disabled with a persistent remote profile" } else { "disabled" }));
    #[cfg(windows)]
    out.push(console_images(backend.ok()));
    out.push(check("rendering", "terminal images", Status::Ok, format!("{} · {} MiB per pane",if config.terminal.images { "on" } else { "off" },config.terminal.images_memory_mb)));
    let (status, policy) = match config.terminal.image_file_transfer {
        aster_vt::ImageFileTransfer::Off => (Status::Ok, "off"),
        aster_vt::ImageFileTransfer::LocalProgramsOnly => (Status::Ok, "local programs only"),
        aster_vt::ImageFileTransfer::Always => (Status::Warn, "always, remote programs may request local files"),
    };
    out.push(check("rendering", "image file access", status, policy));
    out.push(check("rendering", "software rendering setting", Status::Ok, if config.appearance.software_rendering { "on" } else { "off" }));
    out.push(renderer_check(log.as_deref()));
    let terminal = if cfg!(windows) { "ConPTY" } else { "pseudo terminal (openpty)" };
    out.push(check("terminal", "backend", Status::Ok, terminal));
    out.push(check("terminal", "persistent sessions", Status::Ok, if config.terminal.persistent_sessions { "on, shells keep running in the background host" } else { "off" }));
    let shells = P::shells();
    out.push(check("terminal", "shell integration", Status::Ok, if config.terminal.shell_integration { "on" } else { "off" }));
    out.push(check("terminal", "nested integration offers", Status::Ok, if config.terminal.offer_nested_integration {
        format!("on, requires prompt marks, {} excluded hosts", config.terminal.nested_integration_exclusions.len())
    } else { "off".into() }));
    out.extend(shell_checks(&shells, &config));
    if cfg!(windows) {
        let distributions: Vec<_> = shells.iter().filter(|profile| profile.id.starts_with("local:wsl")).map(|profile| profile.name.clone()).collect();
        out.push(if distributions.is_empty() {
            check("wsl", "distributions", Status::Ok, "none found")
        } else {
            check("wsl", "distributions", Status::Ok, distributions.join(", "))
        });
    }
    let lines = config.mouse.wheel_lines();
    let window = config.window;
    #[cfg(target_os = "linux")]
    if config.system.url_scheme {
        let registered = P::url_scheme_registered();
        out.push(check("system", "Aster links", if registered { Status::Ok } else { Status::Warn }, if registered { "registered" } else { "URL handler unavailable" }));
    }
    out.push(check("power", "prevent idle sleep", Status::Ok, if config.power.keep_awake_commands { "transfers and marked commands" } else { "transfers" }));
    out.push(check("window", "initial grid", if window.columns > 1000 || window.rows > 500 { Status::Warn } else { Status::Ok },
        format!("{} × {}, {:?}, remember geometry: {}", window.columns, window.rows, window.start_state, window.remember_geometry)));
    out.push(check("input", "wheel lines", if lines == config.mouse.wheel_lines { Status::Ok } else { Status::Warn },
        format!("{} configured, {lines} effective (1–20)", config.mouse.wheel_lines)));
    for (name, table) in &config.key_tables {
        let invalid: Vec<_> = table.invalid().collect();
        out.push(check("input", "key table", if invalid.is_empty() { Status::Ok } else { Status::Warn },
            if invalid.is_empty() { name.clone() } else { format!("{name}: {}", invalid.join(", ")) }));
    }
    out.push(font_check(&config, &P::font_families(true)));
    let terminal = &config.terminal;
    for tag in config.font.invalid_tags() {
        out.push(check("fonts", "OpenType", Status::Warn, format!("invalid tag or axis coordinate: {tag:?}")));
    }
    let opacity = config.font.faint_opacity;
    out.push(check("fonts", "faint opacity", if (0.2..=1.0).contains(&opacity) { Status::Ok } else { Status::Warn }, format!("{opacity} (0.2–1.0)")));
    let families = P::font_families(false);
    for (label, family) in [("bold family", &terminal.font_bold), ("italic family", &terminal.font_italic), ("bold italic family", &terminal.font_bold_italic)] {
        if !family.is_empty() {
            let found = families.iter().any(|f| f.eq_ignore_ascii_case(family.trim()));
            out.push(check("fonts", label, if found { Status::Ok } else { Status::Warn }, family));
        }
    }
    let valid_stretch = matches!(terminal.font_stretch.as_str(), "condensed" | "semi-condensed" | "normal" | "semi-expanded" | "expanded");
    out.push(check("fonts", "font stretch", if valid_stretch { Status::Ok } else { Status::Warn }, &terminal.font_stretch));
    for range in &terminal.font_ranges {
        let valid = range.bounds().is_some() && families.iter().any(|f| f.eq_ignore_ascii_case(range.family.trim()));
        out.push(check("fonts", "Unicode range", if valid { Status::Ok } else { Status::Warn }, format!("{}..{} {}", range.start, range.end, range.family)));
    }
    let extensions = path.as_deref().and_then(Path::parent).map(|dir| dir.join("extensions"));
    out.push(extension_check(extensions.as_deref(), &config.extensions.disabled));
    out
}

pub fn report<P: Platform>() -> (String, i32) {
    let checks = collect::<P>();
    (format(&checks, P::home_dir().as_deref()), exit_code(&checks))
}

#[cfg(test)]
#[path = "../test/doctor.rs"]
mod tests;
