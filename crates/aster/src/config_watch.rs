use crossbeam_channel::{unbounded, RecvTimeoutError, Sender};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

struct Watch {
    paths: Vec<PathBuf>,
    stamps: Vec<Option<SystemTime>>,
}

impl Watch {
    fn new(paths: Vec<PathBuf>, modified: impl Fn(&Path) -> Option<SystemTime>) -> Self {
        let stamps = paths.iter().map(|path| modified(path)).collect();
        Self { paths, stamps }
    }

    fn changed(&mut self, modified: impl Fn(&Path) -> Option<SystemTime>) -> bool {
        let mut changed = false;
        for (path, previous) in self.paths.iter().zip(&mut self.stamps) {
            let current = modified(path);
            changed |= current != *previous;
            *previous = current;
        }
        changed
    }
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|metadata| metadata.modified()).ok()
}

pub fn start(path: Option<PathBuf>, notify: impl Fn() + Send + 'static) -> io::Result<Sender<Vec<PathBuf>>> {
    let (tx, rx) = unbounded::<Vec<PathBuf>>();
    if let Some(main) = path {
        std::thread::Builder::new().name("aster-config-watch".into()).spawn(move || {
            let mut watch = Watch::new(vec![main.clone()], modified);
            notify();
            loop {
                match rx.recv_timeout(Duration::from_secs(1)) {
                    Ok(mut includes) => {
                        includes.sort_unstable();
                        includes.dedup();
                        includes.retain(|p| p != &main);
                        includes.push(main.clone());
                        if includes != watch.paths {
                            watch = Watch::new(includes, modified);
                            notify();
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        if watch.changed(modified) { notify(); }
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        })?;
    }
    Ok(tx)
}

#[cfg(test)]
#[path = "../test/config_watch.rs"]
mod tests;
