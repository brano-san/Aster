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

pub fn collect<P: Platform>() -> Vec<Check> {
    let mut out = vec![
        check("system", "version", Status::Ok, format!("Aster {}", env!("CARGO_PKG_VERSION"))),
        check("system", "os", Status::Ok, format!("{} {} {}", std::env::consts::OS, P::os_version(), std::env::consts::ARCH).replace("  ", " ")),
    ];
    let path = crate::config_path::<P>();
    let portable = std::env::current_exe().ok().and_then(|exe| exe.parent().map(|dir| dir.join("data"))).is_some_and(|dir| dir.is_dir());
    out.push(check("system", "portable", Status::Ok, if portable { "yes, data folder next to the executable" } else { "no" }));
    let text = path.as_deref().filter(|path| path.exists()).map(std::fs::read_to_string);
    let (config_checks, config) = config_checks(path.as_deref(), text);
    out.extend(config_checks);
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
    let remote_sessions = config.profiles.iter().any(|p| p.ssh_options.as_ref().and_then(|o| o.remote_session) == Some(true));
    let control = config.terminal.multiplexer_integration;
    out.push(check("terminal","multiplexer control mode",if !control && remote_sessions { Status::Warn } else { Status::Ok },
        if control { "enabled" } else if remote_sessions { "disabled with a persistent remote profile" } else { "disabled" }));
    #[cfg(windows)]
    out.push(check("rendering", "local console images", Status::Ok, "System ConPTY filters Sixel and APC in local console sessions. SSH, Telnet, TCP and serial sessions receive both protocols directly."));
    out.push(check("rendering", "terminal images", Status::Ok, format!("{} · {} MiB per pane",if config.terminal.images { "on" } else { "off" },config.terminal.images_memory_mb)));
    out.push(check("rendering", "software rendering setting", Status::Ok, if config.appearance.software_rendering { "on" } else { "off" }));
    out.push(renderer_check(log.as_deref()));
    let terminal = if cfg!(windows) { "ConPTY" } else { "pseudo terminal (openpty)" };
    out.push(check("terminal", "backend", Status::Ok, terminal));
    out.push(check("terminal", "persistent sessions", Status::Ok, if config.terminal.persistent_sessions { "on, shells keep running in the background host" } else { "off" }));
    let shells = P::shells();
    out.push(check("terminal", "shell integration", Status::Ok, if config.terminal.shell_integration { "on" } else { "off" }));
    out.extend(shell_checks(&shells, &config));
    if cfg!(windows) {
        let distributions: Vec<_> = shells.iter().filter(|profile| profile.id.starts_with("local:wsl")).map(|profile| profile.name.clone()).collect();
        out.push(if distributions.is_empty() {
            check("wsl", "distributions", Status::Ok, "none found")
        } else {
            check("wsl", "distributions", Status::Ok, distributions.join(", "))
        });
    }
    for (name, table) in &config.key_tables {
        let invalid: Vec<_> = table.invalid().collect();
        out.push(check("input", "key table", if invalid.is_empty() { Status::Ok } else { Status::Warn },
            if invalid.is_empty() { name.clone() } else { format!("{name}: {}", invalid.join(", ")) }));
    }
    out.push(font_check(&config, &P::font_families(true)));
    let terminal = &config.terminal;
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
