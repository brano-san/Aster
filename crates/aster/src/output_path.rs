use aster_platform::Platform;
use std::path::{Path, PathBuf};

pub fn local_target(target: &str, cwd: Option<&str>) -> Option<(PathBuf, Option<aster_core::file_location::Location>)> {
    let (path, location) = if let Some(uri) = target.get(7..).filter(|_| target[..7].eq_ignore_ascii_case("file://")) {
        let local = local_uri(uri)?;
        (local, None)
    } else {
        let (plain, location) = aster_core::file_location::split(target);
        (PathBuf::from(plain), location)
    };
    let real_path = resolve(path, cwd)?.canonicalize().ok()?;
    Some((PathBuf::from(display_path(&real_path)?), location))
}

pub fn open<P: Platform>(target: &str, cwd: Option<&str>, template: &str, open: impl FnOnce(&str)) -> std::io::Result<Option<std::process::Child>> {
    let invalid = std::io::ErrorKind::InvalidInput;
    let (real_path, location) = local_target(target, cwd).ok_or(invalid)?;
    let metadata = real_path.metadata()?;
    let path = display_path(&real_path).ok_or(invalid)?;
    if metadata.is_file() {
        if let Some(mut command) = configured_editor::<P>(path, location, template) {
            return aster_platform::spawn_lock::spawn(&mut command).map(Some);
        }
        if let Some(child) = open_text_editor::<P>(path) { return Ok(Some(child)); }
        open(Path::new(path).parent().and_then(Path::to_str).ok_or(invalid)?);
    } else if metadata.is_dir() {
        open(path);
    } else {
        return Err(invalid.into());
    }
    Ok(None)
}

pub fn configured_editor<P: Platform>(path: &str, location: Option<aster_core::file_location::Location>, template: &str) -> Option<std::process::Command> {
    if let Some((program, args)) = aster_core::file_location::editor_command(template, path, location) {
        let mut command = P::child_command(program);
        command.args(args);
        return Some(command);
    }
    let editor = std::env::var_os("ASTER_FILE_EDITOR").filter(|editor| !editor.is_empty())?;
    let mut command = P::child_command(editor);
    if let Some(location) = location {
        command.arg("--goto").arg(format!("{path}:{}:{}", location.line, location.column.unwrap_or(1)));
    } else {
        command.arg(path);
    }
    Some(command)
}

fn wsl_mount_path(path: &str) -> Option<PathBuf> {
    let rest = path.strip_prefix("/mnt/")?;
    let mut chars = rest.chars();
    let drive = chars.next().filter(char::is_ascii_alphabetic)?;
    let tail = chars.as_str();
    if !(tail.is_empty() || tail.starts_with('/')) {
        return None;
    }
    Some(PathBuf::from(format!("{}:\\{}", drive.to_ascii_uppercase(), tail.trim_start_matches('/').replace('/', "\\"))))
}

fn resolve(path: PathBuf, cwd: Option<&str>) -> Option<PathBuf> {
    let path = if cfg!(windows) { path.to_str().and_then(wsl_mount_path).unwrap_or(path) } else { path };
    let expanded = if let Ok(rest) = path.strip_prefix("~") {
        PathBuf::from(std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?).join(rest)
    } else if path.is_absolute() {
        path
    } else {
        let cwd = Path::new(cwd?);
        if !cwd.is_absolute() { return None }
        cwd.join(path)
    };
    if !expanded.is_absolute() {
        return None;
    }
    #[cfg(windows)]
    if !local_windows_path(&expanded) {
        return None;
    }
    Some(expanded)
}

#[cfg(windows)]
fn local_windows_path(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_))) &&
        !path.to_string_lossy().get(2..).is_some_and(|rest| rest.contains(':'))
}

fn display_path(path: &Path) -> Option<&str> {
    let text = path.to_str()?;
    #[cfg(windows)]
    {
        let text = text.strip_prefix(r"\\?\").unwrap_or(text);
        local_windows_path(Path::new(text)).then_some(text)
    }
    #[cfg(not(windows))]
    Some(text)
}

fn local_uri(uri: &str) -> Option<PathBuf> {
    let (host, encoded) = uri.split_once('/')?;
    if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") && !crate::sync::local_hostname().is_some_and(|name| host.eq_ignore_ascii_case(&name)) {
        return None;
    }
    let mut path = vec![b'/'];
    let mut bytes = encoded.bytes();
    while let Some(b) = bytes.next() {
        path.push(if b == b'%' {
            let hi = (bytes.next()? as char).to_digit(16)?;
            let lo = (bytes.next()? as char).to_digit(16)?;
            (hi * 16 + lo) as u8
        } else { b });
    }
    let text = String::from_utf8(path).ok()?;
    let path = if cfg!(windows) { text.strip_prefix('/')? } else { &text };
    Some(PathBuf::from(path))
}

#[cfg(target_os = "linux")]
pub fn open_text_editor<P: Platform>(path: &str) -> Option<std::process::Child> {
    ["gnome-text-editor", "kate", "mousepad", "gedit", "xed", "kwrite", "pluma"]
        .iter().find_map(|editor| aster_platform::spawn_lock::spawn(P::child_command(Path::new("/usr/bin").join(editor)).arg(path)).ok())
}

#[cfg(windows)]
pub fn open_text_editor<P: Platform>(path: &str) -> Option<std::process::Child> {
    std::env::var_os("SystemRoot").and_then(|root| {
        aster_platform::spawn_lock::spawn(P::child_command(PathBuf::from(root).join("System32").join("notepad.exe")).arg(path)).ok()
    })
}

#[cfg(test)]
#[path = "../test/output_path.rs"]
mod tests;
