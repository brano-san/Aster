use aster_proto::download::Collision;
use std::collections::HashSet;
use std::fs::File;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

static ACTIVE: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Default::default);

struct Reservation(PathBuf);

impl Drop for Reservation {
    fn drop(&mut self) { ACTIVE.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.0); }
}

pub enum Destination {
    Collision { local: PathBuf, replaceable: bool },
    File(Target, File),
}

pub struct Target {
    _reservation: Reservation,
    local: PathBuf,
    staging: PathBuf,
    committed: bool,
}

impl Target {
    pub fn reserve(dir: &Path, name: &str, choice: Collision) -> io::Result<Destination> {
        std::fs::create_dir_all(dir)?;
        let parent = dir.canonicalize()?;
        let (stem, ext) = name.rfind('.').filter(|&i| i > 0).map_or((name, ""), |i| name.split_at(i));
        for i in 0u64.. {
            let candidate = if i == 0 { name.to_owned() } else { format!("{stem} ({i}){ext}") };
            let key = parent.join(if cfg!(windows) { candidate.to_lowercase() } else { candidate.clone() });
            let local = dir.join(candidate);
            let reservation = {
                let mut active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
                if !active.insert(key.clone()) {
                    if choice == Collision::KeepBoth { continue; }
                    return Ok(Destination::Collision { local, replaceable: false });
                }
                Reservation(key)
            };
            let (staging, file) = match File::create_new(&local) {
                Ok(file) => (local.clone(), file),
                Err(e) if e.kind() == ErrorKind::AlreadyExists || local.symlink_metadata().is_ok() => {
                    if choice == Collision::KeepBoth { continue; }
                    let replaceable = local.symlink_metadata()?.file_type().is_file();
                    if choice != Collision::Overwrite || !replaceable { return Ok(Destination::Collision { local, replaceable }); }
                    let mut index = 0u64;
                    loop {
                        let directory = dir.join(format!(".aster-download-{}-{index}.part", std::process::id()));
                        match std::fs::create_dir(&directory) {
                            Ok(()) => {
                                let path = directory.join("data");
                                match File::create_new(&path) {
                                    Ok(file) => break (path, file),
                                    Err(error) => {
                                        let _ = std::fs::remove_dir(directory);
                                        return Err(error);
                                    }
                                }
                            }
                            Err(e) if e.kind() == ErrorKind::AlreadyExists => index += 1,
                            Err(e) => return Err(e),
                        }
                    }
                }
                Err(e) => return Err(e),
            };
            return Ok(Destination::File(Self { _reservation: reservation, local, staging, committed: false }, file));
        }
        unreachable!()
    }

    pub fn finish(mut self) -> io::Result<PathBuf> {
        if self.staging != self.local { std::fs::rename(&self.staging, &self.local)?; }
        self.committed = true;
        Ok(self.local.clone())
    }
}

impl Drop for Target {
    fn drop(&mut self) {
        if !self.committed { let _ = std::fs::remove_file(&self.staging); }
        if self.staging != self.local {
            if let Some(dir) = self.staging.parent() { let _ = std::fs::remove_dir(dir); }
        }
    }
}

#[cfg(test)]
#[path = "../test/download_target.rs"]
mod tests;
