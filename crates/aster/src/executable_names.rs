use std::ffi::OsString;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct Index {
    path: OsString,
    extensions: OsString,
    refreshed: Instant,
    names: Vec<String>,
}

static INDEX: Mutex<Option<Arc<Index>>> = Mutex::new(None);

fn environment() -> (OsString, OsString) {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let extensions = std::env::var_os("PATHEXT").unwrap_or_else(|| ".COM;.EXE;.BAT;.CMD".into());
    (path, extensions)
}

pub fn find(word: &str) -> Option<String> {
    let key = environment();
    let name = lookup(word, &INDEX, &key.0, &key.1, scan)?;
    (key == environment()).then_some(name)
}

fn scan(path: &std::ffi::OsStr, extensions: &std::ffi::OsStr) -> Vec<String> {
    let mut names = Vec::new();
    for dir in std::env::split_paths(path).filter(|dir| dir.is_absolute()) {
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        for entry in entries.flatten() {
            if let Some(name) = executable(&entry.path(), extensions) { names.push(name); }
        }
    }
    names.sort_unstable();
    names.dedup();
    names
}

fn lookup(word: &str, cache: &Mutex<Option<Arc<Index>>>, path: &std::ffi::OsStr, extensions: &std::ffi::OsStr, scan: impl FnOnce(&std::ffi::OsStr, &std::ffi::OsStr) -> Vec<String>) -> Option<String> {
    let current = cache.lock().ok()?.clone();
    let index = if let Some(index) = current.filter(|i| i.path == path && i.extensions == extensions && i.refreshed.elapsed() < Duration::from_secs(60)) {
        index
    } else {
        let names = scan(path, extensions);
        #[cfg(test)]
        tests::COPIED.set(tests::COPIED.get()+path.len()+extensions.len());
        let (path, extensions) = (path.to_owned(), extensions.to_owned());
        let fresh = Arc::new(Index { path, extensions, refreshed: Instant::now(), names });
        *cache.lock().ok()? = Some(fresh.clone());
        fresh
    };
    aster_core::corrections::closest(word, index.names.iter().map(String::as_str)).map(str::to_owned)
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

#[cfg(test)]
#[path = "../test/executable_names.rs"]
mod tests;
