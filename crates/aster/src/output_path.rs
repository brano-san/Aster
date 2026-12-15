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

#[cfg(any(test, target_os = "linux"))]
fn wait_editor(command: &mut std::process::Command) -> bool {
    command.status().is_ok()
}

fn launch_editor(command: &mut std::process::Command) -> bool {
    #[cfg(target_os = "linux")]
    { wait_editor(command) }
    #[cfg(windows)]
    { command.spawn().is_ok() }
}

pub fn open<P: Platform>(target: &str, cwd: Option<&str>, template: &str, open: impl FnOnce(&str)) -> bool {
    let Some((real_path, location)) = local_target(target, cwd) else { return false };
    let Ok(metadata) = real_path.metadata() else { return false };
    let Some(path) = display_path(&real_path) else { return false };
    if metadata.is_file() {
        if let Some((program, args)) = aster_core::file_location::editor_command(template, path, location) {
            return launch_editor(P::child_command(program).args(args));
        }
        let editor = std::env::var_os("ASTER_FILE_EDITOR").filter(|editor| !editor.is_empty());
        if let Some(editor) = editor {
            let mut command = P::child_command(editor);
            if let Some(location) = location {
                command.arg("--goto").arg(format!("{path}:{}:{}", location.line, location.column.unwrap_or(1)));
            } else {
                command.arg(path);
            }
            return launch_editor(&mut command);
        }
        if !open_text_editor::<P>(path) {
            let Some(parent) = Path::new(path).parent().and_then(Path::to_str) else { return false };
            open(parent);
        }
        return true;
    }
    if metadata.is_dir() {
        open(path);
        return true;
    }
    false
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
fn open_text_editor<P: Platform>(path: &str) -> bool {
    ["gnome-text-editor", "kate", "mousepad", "gedit", "xed", "kwrite", "pluma"]
        .iter().any(|editor| launch_editor(P::child_command(Path::new("/usr/bin").join(editor)).arg(path)))
}

#[cfg(windows)]
fn open_text_editor<P: Platform>(path: &str) -> bool {
    std::env::var_os("SystemRoot").is_some_and(|root| {
        P::child_command(PathBuf::from(root).join("System32").join("notepad.exe")).arg(path).spawn().is_ok()
    })
}

#[cfg(test)]
#[path = "../test/output_path.rs"]
mod tests;
