use aster_core::git_diff::{Change, DiffError, Job, ResultData, Target};
use aster_platform::Platform;
use std::io;
use std::path::{Component, Path, PathBuf};

#[derive(Default)]
pub struct Views(std::collections::HashMap<u64, std::sync::Arc<()>>);

impl Views {
    pub fn start(&mut self, pane: u64) -> impl Fn() -> bool + 'static {
        let view = std::sync::Arc::new(());
        let closed = std::sync::Arc::downgrade(&view);
        self.0.insert(pane, view);
        move || closed.strong_count() == 0
    }

    pub fn moved(&mut self, target: &mut Self, pane: u64) {
        if let Some(view) = self.0.remove(&pane) { target.0.insert(pane, view); }
    }

    pub fn retain(&mut self, live: impl Fn(u64) -> bool) { self.0.retain(|pane, _| live(*pane)); }
}

fn git<P: Platform>(cwd: &Path, args: &[&str], paths: &[&Path], diff_exit: bool) -> Result<Vec<u8>, DiffError> {
    let mut cmd = if args.first() == Some(&"rev-parse") { crate::git_command::reading::<P>(cwd) } else { crate::git_command::changes::<P>(cwd)? };
    cmd.args(["--literal-pathspecs", "--no-pager"]).args(args).args(paths).env("LC_ALL", "C");
    let output = crate::command_output::run::<P>(cmd).map_err(|error| {
        if error.kind() == io::ErrorKind::FileTooLarge { DiffError::Limit } else { error.into() }
    })?;
    if !output.status.success() && !(diff_exit && output.status.code() == Some(1)) {
        let message = String::from_utf8_lossy(&output.stderr);
        return Err(DiffError::Exit(output.status.code(), message.trim().into()));
    }
    Ok(output.stdout)
}

fn relative(bytes: &[u8]) -> Result<PathBuf, DiffError> {
    #[cfg(unix)]
    let path = {
        use std::os::unix::ffi::OsStrExt;
        PathBuf::from(std::ffi::OsStr::from_bytes(bytes))
    };
    #[cfg(not(unix))]
    let path = PathBuf::from(std::str::from_utf8(bytes).map_err(|_| DiffError::Path)?);
    if path.as_os_str().is_empty() || path.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(DiffError::Path);
    }
    Ok(path)
}

fn parse(bytes: &[u8]) -> Result<Vec<Change>, DiffError> {
    let mut records = bytes.split(|&b| b == 0);
    let mut changes = vec![];
    while let Some(record) = records.next().filter(|r| !r.is_empty()) {
        if record.len() < 4 || record[2] != b' ' { return Err(DiffError::Status); }
        let status = [record[0], record[1]];
        let path = relative(&record[3..])?;
        let old = if status.iter().any(|b| matches!(b, b'R' | b'C')) {
            Some(relative(records.next().ok_or(DiffError::Original)?)?)
        } else { None };
        changes.push(Change { status, path, old });
    }
    Ok(changes)
}

fn read<P: Platform>(job: Job) -> Result<ResultData, DiffError> {
    match job {
        Job::List(Target { cwd, pid, fallback }) => {
            let cwd = cwd.filter(|p| p.is_absolute()).or_else(|| pid.and_then(crate::process_folder::current::<P>).map(PathBuf::from)).or(fallback)
                .filter(|p| p.is_absolute()).ok_or(DiffError::Cwd)?;
            let path = match git::<P>(&cwd, &["rev-parse", "--show-toplevel"], &[], false) {
                Err(DiffError::Exit(_, detail)) if detail.contains("not a git repository") => return Ok(ResultData::NoRepository),
                path => path?,
            };
            let root = PathBuf::from(std::str::from_utf8(&path).map_err(|_| DiffError::Path)?.trim_end_matches(['\r', '\n']));
            let bytes = git::<P>(&root, &["status", "--porcelain=v1", "-z", "--untracked-files=all", "--ignore-submodules=dirty"], &[], false)?;
            Ok(ResultData::Files(root, parse(&bytes)?))
        }
        Job::Patch(root, entry) => {
            let mut paths = vec![entry.path.as_path()];
            if let Some(old) = &entry.old { paths.push(old); }
            let mut output = Vec::new();
            if entry.status == *b"??" {
                output = git::<P>(&root, &["diff", "--no-index", "--no-color", "--no-ext-diff", "--no-textconv", "--", "/dev/null"], &paths, true)?;
            } else {
                if entry.status[0] != b' ' {
                    output = git::<P>(&root, &["diff", "--cached", "--no-color", "--no-ext-diff", "--no-textconv", "--"], &paths, false)?;
                }
                if entry.status[1] != b' ' {
                    output.extend(git::<P>(&root, &["diff", "--no-color", "--no-ext-diff", "--no-textconv", "--ignore-submodules=dirty", "--"], &paths, false)?);
                }
            }
            Ok(ResultData::Patch(String::from_utf8_lossy(&output).lines().map(str::to_owned).collect()))
        }
    }
}

pub fn run<P: Platform>(job: Job, closed: impl Fn() -> bool + 'static) -> Result<ResultData, DiffError> {
    crate::command_output::within(std::time::Duration::from_secs(120), closed, || read::<P>(job))
}

#[cfg(test)]
#[path = "../test/git_diff.rs"]
mod tests;
