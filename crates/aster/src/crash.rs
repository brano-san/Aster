use std::backtrace::Backtrace;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

static EXTENSIONS: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
const SECOND: u128 = 1_000_000_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ExtensionStartup { Enabled, AwaitingAnswer, SafeMode }

impl ExtensionStartup {
    pub fn new(safe: bool, offer: bool) -> Self {
        if safe { Self::SafeMode } else if offer { Self::AwaitingAnswer } else { Self::Enabled }
    }

    pub fn answer(self, yes: bool) -> Self {
        if self != Self::AwaitingAnswer { self } else if yes { Self::SafeMode } else { Self::Enabled }
    }
}

#[derive(Default)]
pub struct Notice {
    pub report: Option<PathBuf>,
    pub offer_safe_mode: bool,
}

fn timestamp() -> u128 { SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos() }

pub fn active_extensions(snapshot: &aster_core::extensions::Snapshot) {
    use aster_core::extensions::Status;
    let active = snapshot.installed.iter().filter(|e| matches!(e.status, Status::Running | Status::Starting)).map(|e| e.manifest.id.clone()).collect();
    *EXTENSIONS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner()) = active;
}

fn within_minute(start: u128, crash: u128) -> bool { crash.checked_sub(start).is_some_and(|elapsed| elapsed <= 60 * SECOND) }

fn decision(starts: &[u128], reports: &[(u128, u128, PathBuf)]) -> Notice {
    let previous = starts.iter().rev().take(2).copied().collect::<Vec<_>>();
    let latest = reports.iter().filter(|(at, _, _)| previous.first().is_none_or(|start| at >= start)).max_by_key(|r| r.0);
    Notice {
        report: latest.map(|r| r.2.clone()),
        offer_safe_mode: previous.len() == 2 && previous.iter().all(|&start| reports.iter().any(|&(at, owner, _)| owner == start && within_minute(start, at))),
    }
}

fn history(dir: &Path) -> io::Result<Notice> {
    let mut starts = Vec::new();
    let mut files = Vec::new();
    for entry in dir.read_dir()? {
        let entry = entry?;
        if !entry.file_type()?.is_file() { continue; }
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if let Some(start) = name.strip_prefix("start-").and_then(|s| s.strip_suffix(".stamp")).and_then(|s| s.parse::<u128>().ok()) {
            starts.push(start);
        } else if let Some(stamp) = name.strip_prefix("crash-").and_then(|s| s.strip_suffix(".txt")).and_then(|s| s.parse::<u128>().ok()) {
            files.push((stamp, entry.path()));
        }
    }
    files.sort_unstable_by_key(|(stamp, _)| std::cmp::Reverse(*stamp));
    for (_, path) in files.drain(20.min(files.len())..) {
        if let Err(error) = std::fs::remove_file(&path) {
            if error.kind() != io::ErrorKind::NotFound { tracing::warn!(?path, %error, "could not prune crash report"); }
        }
    }
    starts.sort_unstable();
    let oldest = starts.iter().rev().nth(1).or(starts.last()).copied().unwrap_or(0);
    let reports = files.into_iter().filter(|(at, _)| *at >= oldest).filter_map(|(at, path)| {
        let f = File::open(&path).ok()?;
        let mut line = String::new();
        use std::io::Read;
        BufReader::new(f.take(128)).read_line(&mut line).ok()?;
        let owner = line.trim().strip_prefix("Start: ").and_then(|s| s.parse().ok()).unwrap_or(0);
        Some((at, owner, path))
    }).collect::<Vec<_>>();
    for start in starts.iter().rev().skip(8) { let _ = std::fs::remove_file(dir.join(format!("start-{start}.stamp"))); }
    Ok(decision(&starts, &reports))
}

pub fn begin(dir: &Path, create_private: fn(&Path) -> io::Result<File>) -> io::Result<Notice> {
    std::fs::create_dir_all(dir)?;
    let notice = history(dir)?;
    let start = loop {
        let now = timestamp();
        match File::create_new(dir.join(format!("start-{now}.stamp"))) {
            Ok(_) => break now,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };
    let dir = dir.to_owned();
    let prior = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if std::thread::current().name() == Some("aster-image-decode") {
            tracing::warn!("image decoder panicked: {info}");
            return;
        }
        let at = timestamp();
        if let Ok(mut report) = create_private(&dir.join(format!("crash-{at}.txt"))) {
            let active = EXTENSIONS.get().and_then(|e| e.try_lock().ok()).map(|e| e.join(", ")).unwrap_or_default();
            let thread = std::thread::current();
            let _ = writeln!(report, "Start: {start}\nVersion: {}\nOS: {} {}\nThread: {}\nExtensions: {active}\n{info}\n{}",
                env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH, thread.name().unwrap_or("(unnamed)"), Backtrace::force_capture());
            let _ = report.flush();
        }
        prior(info);
    }));
    Ok(notice)
}

#[cfg(test)]
#[path = "../test/crash.rs"]
mod tests;
