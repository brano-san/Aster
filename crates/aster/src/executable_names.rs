use std::ffi::OsString;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

struct Index {
    path: OsString,
    extensions: OsString,
    refreshed: Instant,
    names: Vec<String>,
}

static INDEX: Mutex<Option<Index>> = Mutex::new(None);

pub fn find(word: &str) -> Option<String> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let extensions = std::env::var_os("PATHEXT").unwrap_or_else(|| ".COM;.EXE;.BAT;.CMD".into());
    let mut index = INDEX.lock().ok()?;
    if index.as_ref().is_none_or(|i| i.path != path || i.extensions != extensions || i.refreshed.elapsed() >= Duration::from_secs(60)) {
        let mut names = Vec::new();
        for dir in std::env::split_paths(&path).filter(|dir| dir.is_absolute()) {
            let Ok(entries) = std::fs::read_dir(dir) else { continue };
            for entry in entries.flatten() {
                if let Some(name) = executable(&entry.path(), &extensions) { names.push(name); }
            }
        }
        names.sort_unstable();
        names.dedup();
        *index = Some(Index { path, extensions, refreshed: Instant::now(), names });
    }
    aster_core::corrections::closest(word, index.as_ref()?.names.iter().map(String::as_str)).map(str::to_owned)
}

#[cfg(windows)]
fn executable(path: &Path, extensions: &std::ffi::OsStr) -> Option<String> {
    let ext = path.extension()?.to_str()?;
    (extensions.to_string_lossy().split(';').any(|allowed| allowed.trim_start_matches('.').eq_ignore_ascii_case(ext)) && path.is_file())
        .then(|| path.file_stem()?.to_str().map(str::to_owned)).flatten()
}

#[cfg(unix)]
fn executable(path: &Path, _: &std::ffi::OsStr) -> Option<String> {
    use std::os::unix::fs::PermissionsExt;
    let metadata = path.metadata().ok()?;
    (metadata.is_file() && metadata.permissions().mode() & 0o111 != 0).then(|| path.file_name()?.to_str().map(str::to_owned)).flatten()
}
