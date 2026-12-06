use aster_core::command_history::Entry;
use aster_platform::WindowId;
use crossbeam_channel::{unbounded, Sender};
use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::time::SystemTime;

const CAP: usize = 10_000;
const PRUNE: usize = 1000;

pub enum Job {
    Append(WindowId, Entry),
    Read(WindowId, u64),
}

pub enum Reply {
    Error(WindowId, String),
    Loaded(WindowId, u64, Result<Vec<Entry>, String>),
}

pub fn start(path: Option<PathBuf>, reply: impl Fn(Reply) + Send + 'static) -> io::Result<(Sender<Job>, std::thread::JoinHandle<()>)> {
    let (tx, rx) = unbounded();
    let worker = std::thread::Builder::new().name("aster-command-history".into()).spawn(move || {
        let mut store = path.map(|path| Store { path, stamp: None, reported_bad: 0 });
        for job in rx {
            let store = store.as_mut().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "data directory unavailable"));
            match job {
                Job::Append(window, entry) => {
                    if let Err(error) = store.and_then(|s| s.append(&entry)) { reply(Reply::Error(window, error.to_string())); }
                }
                Job::Read(window, request) => reply(Reply::Loaded(window, request, store.and_then(|s| s.read()).map_err(|e| e.to_string()))),
            }
        }
    })?;
    Ok((tx, worker))
}

struct Records {
    rows: VecDeque<Entry>,
    bad: usize,
    valid: u64,
    newline: bool,
}

impl Records {
    fn load(file: &File) -> io::Result<Self> {
        let mut rows = VecDeque::new();
        let mut valid = 0;
        let mut bad = 0;
        let mut newline = true;
        let mut reader = BufReader::new(file);
        let mut bytes = Vec::new();
        loop {
            bytes.clear();
            if reader.read_until(b'\n', &mut bytes)? == 0 { break; }
            let terminated = bytes.ends_with(b"\n");
            let entry = match serde_json::from_slice(&bytes) {
                Ok(entry) => entry,
                Err(_) if !terminated => break,
                Err(_) => { bad += 1; valid += bytes.len() as u64; newline = true; continue; }
            };
            if rows.len() == CAP { rows.pop_front(); }
            rows.push_back(entry);
            valid += bytes.len() as u64;
            newline = terminated;
        }
        Ok(Self { rows, bad, valid, newline })
    }
}

struct Store {
    path: PathBuf,
    reported_bad: usize,
    stamp: Option<(u64, SystemTime, usize)>,
}

impl Store {
    fn lock(&self) -> io::Result<File> {
        #[cfg(windows)]
        use aster_platform_windows::config_lock::lock;
        #[cfg(target_os = "linux")]
        use aster_platform_linux::config_lock::lock;
        if let Some(dir) = self.path.parent() { std::fs::create_dir_all(dir)?; }
        lock(&self.path.with_extension("jsonl.lock"))
    }

    fn records(&mut self, file: &File) -> io::Result<Records> {
        let records = Records::load(file)?;
        if records.bad != 0 && records.bad != self.reported_bad { tracing::warn!(count = records.bad, "skipping invalid command history records"); }
        self.reported_bad = records.bad;
        Ok(records)
    }

    fn read(&mut self) -> io::Result<Vec<Entry>> {
        let _lock = self.lock()?;
        match File::open(&self.path) {
            Ok(file) => Ok(self.records(&file)?.rows.into()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }

    fn append(&mut self, entry: &Entry) -> io::Result<()> {
        let _lock = self.lock()?;
        let mut options = OpenOptions::new();
        options.read(true).write(true).truncate(false).create(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&self.path)?;
        let meta = file.metadata()?;
        let mut count = self.stamp.take().filter(|(len, modified, _)| *len == meta.len() && Some(*modified) == meta.modified().ok()).map(|(_, _, n)| n);
        if count.is_none_or(|n| n >= CAP) {
            let mut records = self.records(&file)?;
            count = Some(records.rows.len());
            if records.rows.len() >= CAP {
                records.rows.drain(..PRUNE);
                records.rows.push_back(entry.clone());
                let mut text = String::new();
                for entry in &records.rows {
                    text.push_str(&serde_json::to_string(entry)?);
                    text.push('\n');
                }
                drop(file);
                crate::config_file::write_text(&self.path, &text, None)?;
                self.reported_bad = 0;
                let meta = self.path.metadata()?;
                self.stamp = meta.modified().ok().map(|time| (meta.len(), time, records.rows.len()));
                return Ok(());
            }
            if records.valid < meta.len() { file.set_len(records.valid)?; }
            file.seek(SeekFrom::End(0))?;
            if !records.newline { file.write_all(b"\n")?; }
        }
        let offset = file.seek(SeekFrom::End(0))?;
        let mut line = serde_json::to_vec(entry)?;
        line.push(b'\n');
        if let Err(error) = file.write_all(&line).and_then(|_| file.sync_data()) {
            file.set_len(offset)?;
            return Err(error);
        }
        let meta = file.metadata()?;
        self.stamp = meta.modified().ok().map(|time| (meta.len(), time, count.unwrap_or(0) + 1));
        Ok(())
    }
}

#[cfg(test)]
#[path = "../test/command_history.rs"]
mod tests;
