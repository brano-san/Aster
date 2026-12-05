use aster_core::git_diff::{Change, Job, ResultData, Target};
use aster_platform::Platform;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

const LIMIT: usize = 8 * 1024 * 1024;

fn git<P: Platform>(cwd: &Path, args: &[&str], paths: &[&Path], diff_exit: bool) -> io::Result<Vec<u8>> {
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(cwd).args(["--literal-pathspecs", "--no-pager"]).args(args).args(paths)
        .env("GIT_OPTIONAL_LOCKS", "0").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = P::spawn_extension(&mut cmd)?;
    let stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    std::thread::scope(|scope| {
        let err = scope.spawn(move || {
            let mut message = Vec::new();
            (&mut stderr).take(8192).read_to_end(&mut message)?;
            io::copy(&mut stderr, &mut io::sink())?;
            Ok::<_, io::Error>(message)
        });
        let mut bytes = vec![];
        let read = stdout.take((LIMIT + 1) as u64).read_to_end(&mut bytes);
        if bytes.len() > LIMIT || read.is_err() { let _ = child.kill(); }
        let status = child.wait()?;
        let error = err.join().map_err(|_| io::Error::other("git stderr unavailable"))??;
        read?;
        if bytes.len() > LIMIT { return Err(io::Error::other("git output exceeds 8 MiB")); }
        if !status.success() && !(diff_exit && status.code() == Some(1)) {
            let message = String::from_utf8_lossy(&error);
            return Err(io::Error::other(format!("git {status}: {}", message.trim())));
        }
        Ok(bytes)
    })
}

fn relative(bytes: &[u8]) -> io::Result<PathBuf> {
    #[cfg(unix)]
    let path = {
        use std::os::unix::ffi::OsStrExt;
        PathBuf::from(std::ffi::OsStr::from_bytes(bytes))
    };
    #[cfg(not(unix))]
    let path = PathBuf::from(std::str::from_utf8(bytes).map_err(io::Error::other)?);
    if path.as_os_str().is_empty() || path.components().any(|c| !matches!(c, Component::Normal(_))) {
        return Err(io::Error::other("invalid repository path"));
    }
    Ok(path)
}

fn parse(bytes: &[u8]) -> io::Result<Vec<Change>> {
    let mut records = bytes.split(|&b| b == 0);
    let mut changes = vec![];
    while let Some(record) = records.next().filter(|r| !r.is_empty()) {
        if record.len() < 4 || record[2] != b' ' { return Err(io::Error::other("invalid git status")); }
        let status = [record[0], record[1]];
        let path = relative(&record[3..])?;
        let old = if status.iter().any(|b| matches!(b, b'R' | b'C')) {
            Some(relative(records.next().ok_or_else(|| io::Error::other("missing original path"))?)?)
        } else { None };
        changes.push(Change { status, path, old });
    }
    Ok(changes)
}

fn read<P: Platform>(job: Job) -> io::Result<ResultData> {
    match job {
        Job::List(Target { cwd, pid, fallback }) => {
            let cwd = cwd.filter(|p| p.is_absolute()).or_else(|| pid.and_then(P::process_cwd).map(PathBuf::from)).or(fallback)
                .filter(|p| p.is_absolute()).ok_or_else(|| io::Error::other("working directory unavailable"))?;
            let path = git::<P>(&cwd, &["rev-parse", "--show-toplevel"], &[], false)?;
            let root = PathBuf::from(std::str::from_utf8(&path).map_err(io::Error::other)?.trim_end_matches(['\r', '\n']));
            let bytes = git::<P>(&root, &["status", "--porcelain=v1", "-z", "--untracked-files=all"], &[], false)?;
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
                    output.extend(git::<P>(&root, &["diff", "--no-color", "--no-ext-diff", "--no-textconv", "--"], &paths, false)?);
                }
            }
            Ok(ResultData::Patch(String::from_utf8_lossy(&output).lines().map(str::to_owned).collect()))
        }
    }
}

pub fn run<P: Platform>(job: Job) -> Result<ResultData, String> { read::<P>(job).map_err(|e| e.to_string()) }

#[cfg(test)]
#[path = "../test/git_diff.rs"]
mod tests;
