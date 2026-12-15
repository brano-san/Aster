use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const MAX_FONT: usize = 128 * 1024 * 1024;
const MAX_FONTS: usize = 512 * 1024 * 1024;

fn fits_font_budget(used: usize, len: usize) -> bool {
    (12..=MAX_FONT).contains(&len) && used <= MAX_FONTS - len
}

#[derive(Default)]
struct State {
    data: std::collections::BTreeMap<PathBuf, &'static [u8]>,
    loading: std::collections::BTreeSet<PathBuf>,
    reserved: usize,
}

#[derive(Default)]
struct Maps {
    state: Mutex<State>,
    complete: std::sync::Condvar,
    #[cfg(test)]
    waiting: Option<std::sync::mpsc::Sender<std::thread::ThreadId>>,
}

impl Maps {
    fn load<R: Read>(&self, path: &Path, open: impl FnOnce() -> Option<(usize, R)>) -> Option<&'static [u8]> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        while state.loading.contains(path) {
            #[cfg(test)]
            if let Some(waiting) = &self.waiting { let _ = waiting.send(std::thread::current().id()); }
            state = self.complete.wait(state).unwrap_or_else(|e| e.into_inner());
        }
        if let Some(data) = state.data.get(path) { return Some(data); }
        state.loading.insert(path.to_owned());
        drop(state);
        let result = open().and_then(|(len, mut file)| {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if !fits_font_budget(state.reserved, len) { return None; }
            state.reserved += len;
            drop(state);
            let mut bytes = Vec::new();
            if bytes.try_reserve_exact(len).is_ok() {
                bytes.resize(len, 0);
                if file.read_exact(&mut bytes).is_ok() { return Some(bytes.leak() as &'static [u8]); }
            }
            drop(bytes);
            self.state.lock().unwrap_or_else(|e| e.into_inner()).reserved -= len;
            None
        });
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(data) = result { state.data.insert(path.to_owned(), data); }
        state.loading.remove(path);
        drop(state);
        self.complete.notify_all();
        result
    }
}

pub fn load<R: Read>(path: &Path, open: impl FnOnce() -> Option<(usize, R)>) -> Option<&'static [u8]> {
    static MAPS: std::sync::OnceLock<Maps> = std::sync::OnceLock::new();
    MAPS.get_or_init(Maps::default).load(path, open)
}

#[cfg(test)]
#[path = "../test/font_maps.rs"]
mod tests;
