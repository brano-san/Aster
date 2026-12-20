use aster_core::git_diff::DiffError;
use aster_core::file_finder::{Hit, Update, Work, RESULT_LIMIT, compile_content};
use aster_platform::Platform;
use std::fs;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::Ordering;
use crate::command_output;
use std::time::{Duration, Instant};

const FILE_LIMIT: usize = 200_000;
const CONTENT_LIMIT: u64 = 4 * 1024 * 1024;

fn walk(root: &Path, closed: impl Fn() -> bool) -> io::Result<Vec<String>> {
    let mut files = Vec::new();
    if closed() { return Ok(files); }
    let mut directories = vec![fs::read_dir(root)?];
    while let Some(dir) = directories.last_mut() {
        if closed() || files.len() == FILE_LIMIT { break; }
        let Some(entry) = dir.next() else { directories.pop(); continue };
        let Ok(entry) = entry else { continue };
        let Ok(kind) = entry.file_type() else { continue };
        let path = entry.path();
        if kind.is_dir() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !name.starts_with('.') && !matches!(&*name, "target" | "node_modules") {
                if let Ok(children) = fs::read_dir(path) { directories.push(children); }
            }
        } else if kind.is_file() {
            if let Some(relative) = path.strip_prefix(root).ok().and_then(Path::to_str) { files.push(relative.to_owned()); }
        }
    }
    Ok(files)
}

fn git_files<P: Platform>(root: &Path, cwd: &Path) -> Result<Vec<String>, DiffError> {
    command_output::check()?;
    let canonical = fs::canonicalize(root)?;
    let cwd = fs::canonicalize(cwd)?;
    let prefix = cwd.strip_prefix(&canonical).map_err(|_| DiffError::Path)?;
    let mut command = Command::new("git");
    command.arg("-C").arg(root).args(["--literal-pathspecs", "ls-files", "-co", "--exclude-standard", "-z", "--"]);
    if !prefix.as_os_str().is_empty() { command.arg(prefix); }
    command.env("GIT_OPTIONAL_LOCKS", "0").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let prefix = prefix.to_owned();
    let (input, writer) = io::pipe()?;
    let (tx, rx) = std::sync::mpsc::channel();
    let _reader = P::child_pipe(input)?.spawn(move |input| {
        let _ = tx.send(read_index(input, &prefix));
    })?;
    command_output::check()?;
    let mut task = P::spawn_task(command.stdout(writer))?;
    drop(command);
    finish_index(&mut task.child, task.stop_tree, rx)
}

fn read_index(input: &mut dyn Read, prefix: &Path) -> io::Result<Vec<String>> {
    let mut files = Vec::new();
    for record in BufReader::new(input).split(0) {
        let record = record?;
        let Ok(path) = std::str::from_utf8(&record) else { continue };
        if let Ok(relative) = Path::new(path).strip_prefix(prefix) {
            if let Some(relative) = relative.to_str() {
                files.push(relative.to_owned());
                if files.len() == FILE_LIMIT { break; }
            }
        }
    }
    Ok(files)
}

fn finish_index(child: &mut std::process::Child, stop_tree: Box<dyn FnOnce()>, rx: std::sync::mpsc::Receiver<io::Result<Vec<String>>>) -> Result<Vec<String>, DiffError> {
    let (exit, files) = command_output::collect(child, stop_tree, rx, |files| files.map(Some), |files| files.len() == FILE_LIMIT)
        .map_err(|error| if error.kind() == io::ErrorKind::BrokenPipe { DiffError::Reader } else { error.into() })?;
    if exit.success() || files.len() == FILE_LIMIT { Ok(files) }
    else { Err(DiffError::Exit(exit.code(), String::new())) }
}

fn index<P: Platform>(work: &Work) -> Result<(PathBuf, Vec<String>), DiffError> {
    command_output::check()?;
    let absolute = |value: &str| Path::new(value).is_absolute().then(|| PathBuf::from(value));
    let cwd = work.cwd.as_deref().and_then(absolute)
        .or_else(|| work.pid.and_then(crate::process_folder::current::<P>).as_deref().and_then(absolute))
        .or_else(|| work.fallback.as_deref().and_then(absolute)).ok_or(DiffError::Cwd)?;
    let mut list = match cwd.to_str().and_then(crate::git_info::root::<P>) {
        Some(root) => git_files::<P>(Path::new(&root), &cwd)?,
        None => {
            command_output::check()?;
            walk(&cwd, || command_output::check().is_err())?
        }
    };
    command_output::check()?;
    list.sort_unstable();
    list.dedup();
    Ok((cwd, list))
}

fn text(path: &Path) -> Option<String> {
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > CONTENT_LIMIT { return None; }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    let mut file = fs::File::open(path).ok()?.take(CONTENT_LIMIT + 1);
    (&mut file).take(8192).read_to_end(&mut bytes).ok()?;
    if bytes.contains(&0) { return None; }
    file.read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= CONTENT_LIMIT).then(|| String::from_utf8_lossy(&bytes).into_owned())
}

fn search(cwd: &Path, list: &[String], query: &str, stale: impl Fn() -> bool, mut send: impl FnMut(Vec<Hit>)) -> Result<(), String> {
    if let Some(pattern) = query.strip_prefix('>') {
        let pattern = pattern.trim_start();
        if pattern.is_empty() { return Ok(()); }
        let regex = compile_content(pattern)?;
        let mut batch = Vec::new();
        let mut count = 0;
        let mut last = Instant::now();
        for path in list {
            if stale() { return Ok(()); }
            let Some(contents) = text(&cwd.join(path)) else { continue };
            for (line, value) in contents.lines().enumerate() {
                if line % 64 == 0 && stale() { return Ok(()); }
                if regex.is_match(value) {
                    let preview: String = value.trim().chars().take(180).collect();
                    batch.push(Hit { relative: path.clone(), detail: format!("{} · {preview}", line + 1) });
                    count += 1;
                    if count == 1 || batch.len() >= 32 || last.elapsed() >= Duration::from_millis(60) {
                        send(std::mem::take(&mut batch));
                        last = Instant::now();
                    }
                    if count == RESULT_LIMIT { break; }
                }
            }
            if count == RESULT_LIMIT { break; }
        }
        if !batch.is_empty() && !stale() { send(batch); }
    } else {
        let scoring = aster_core::fuzzy::Query::new(query);
        let mut best = std::collections::BinaryHeap::new();
        for (index, path) in list.iter().enumerate() {
            if stale() { return Ok(()); }
            if let Some(score) = scoring.score(path) {
                best.push((std::cmp::Reverse(score), index));
                if best.len() > RESULT_LIMIT { best.pop(); }
                if query.is_empty() && best.len() == RESULT_LIMIT { break; }
            }
        }
        send(best.into_sorted_vec().into_iter().map(|(_, i)| Hit { relative: list[i].clone(), detail: String::new() }).collect());
    }
    Ok(())
}

pub fn run<P: Platform>(work: Work, post: impl Fn(Update)) {
    let generation = work.generation.clone();
    let index = command_output::within(Duration::from_secs(300), move || generation.load(Ordering::Acquire) == u64::MAX, || index::<P>(&work));
    while let Ok(mut job) = work.queries.recv() {
        for newer in work.queries.try_iter() { job = newer; }
        let (generation, query) = job;
        let stale = || work.generation.load(Ordering::Acquire) != generation;
        if stale() { continue; }
        let cwd = index.as_ref().map(|(cwd, _)| cwd.clone()).unwrap_or_default();
        let update = |hits, done, error| post(Update { id: work.id, generation, cwd: cwd.clone(), hits, done, error });
        let result = match &index {
            Ok((_, list)) => search(&cwd, list, &query, stale, |hits| { if !stale() { update(hits, false, None); } }),
            Err(error) => Err(error.message()),
        };
        if !stale() { update(Vec::new(), true, result.err()); }
    }
}

#[cfg(test)]
#[path = "../test/file_finder.rs"]
mod tests;
