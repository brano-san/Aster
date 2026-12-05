use crate::app::{App, Effect};
use crate::i18n::{t, tf};
use crate::overlay::{OverlayKind, Pick};
use crate::panes::PaneId;
use std::path::PathBuf;
use std::sync::{Arc, atomic::{AtomicU64, Ordering}, mpsc};

pub const RESULT_LIMIT: usize = 256;

#[derive(Debug)]
struct Channel {
    generation: Arc<AtomicU64>,
    send: mpsc::Sender<(u64, String)>,
}

impl Drop for Channel {
    fn drop(&mut self) { self.generation.store(u64::MAX, Ordering::Release); }
}

#[derive(Clone, Debug)]
pub struct Hit {
    pub relative: String,
    pub detail: String,
}

#[derive(Clone, Debug)]
pub(crate) struct Finder {
    id: u64,
    channel: Arc<Channel>,
    query: Option<String>,
    cwd: PathBuf,
    pub status: String,
    hits: Vec<Hit>,
}

pub struct Work {
    pub id: u64,
    pub generation: Arc<AtomicU64>,
    pub queries: mpsc::Receiver<(u64, String)>,
    pub cwd: Option<String>,
    pub pid: Option<u32>,
    pub fallback: Option<String>,
}

pub struct Update {
    pub id: u64,
    pub generation: u64,
    pub cwd: PathBuf,
    pub hits: Vec<Hit>,
    pub done: bool,
    pub error: Option<String>,
}

pub fn compile_content(pattern: &str) -> Result<regex::Regex, String> {
    regex::Regex::new(pattern).map_err(|e| e.to_string())
}

impl Finder {
    fn new(cwd: Option<String>, pid: Option<u32>, fallback: Option<String>) -> (Self, Work) {
        let id = crate::search_sessions::next_id();
        let (send, queries) = mpsc::channel();
        let generation = Arc::new(AtomicU64::new(0));
        let channel = Arc::new(Channel { generation: generation.clone(), send });
        let finder = Self { id, channel, query: None, cwd: PathBuf::new(), status: String::new(), hits: vec![] };
        (finder, Work { id, generation, queries, cwd, pid, fallback })
    }

    pub(crate) fn edit(&mut self, query: &str) -> bool {
        if self.query.as_deref() == Some(query) { return false; }
        self.query = Some(query.to_owned());
        self.hits.clear();
        let version = self.channel.generation.fetch_add(1, Ordering::AcqRel) + 1;
        self.status = if self.channel.send.send((version, query.to_owned())).is_ok() { t("Searching files…") } else { t("File search stopped") }.into();
        true
    }
}

impl App {
    pub(crate) fn finder_pane(&self) -> Option<PaneId> {
        let id = self.focused_pane()?;
        let p = self.panes.get(&id)?;
        (p.profile.is_local() && !p.profile.viewer && !p.profile.is_wsl() && p.exited.is_none()).then_some(id)
    }

    pub(crate) fn open_file_finder(&mut self) {
        let Some(pane) = self.finder_pane() else { return };
        let p = &self.panes[&pane];
        let (state, request) = Finder::new(p.terminal.lock().cwd().map(str::to_owned), p.cwd_probe_pid(), p.profile.cwd.clone());
        self.open_overlay(OverlayKind::FindFile(pane));
        if let Some(o) = &mut self.overlay { o.finder = Some(state); o.refresh_filter(); }
        self.push(Effect::FindFile(request));
    }

    pub fn file_search_update(&mut self, update: Update) {
        let Some(overlay) = &mut self.overlay else { return };
        let Some(state) = overlay.finder.as_mut().filter(|s| s.id == update.id && s.channel.generation.load(Ordering::Acquire) == update.generation) else { return };
        state.cwd = update.cwd;
        let start = state.hits.len();
        state.hits.extend(update.hits);
        state.status = if let Some(error) = update.error { tf("File search: {error}", &[("error", &error)]) }
            else if update.done { t("No matches").into() } else { t("Searching files…").into() };
        for (index, hit) in state.hits.iter().enumerate().skip(start) {
            overlay.items.push(Pick { label: hit.relative.clone(), hint: hit.detail.clone(), value: index.to_string(), ..Pick::default() });
            overlay.shown.push((index, Vec::new()));
        }
        self.dirty = true;
    }

    pub(crate) fn choose_file_hit(&mut self, pane: PaneId, value: &str, view: bool) {
        if self.finder_pane() != Some(pane) { return; }
        let Some(state) = self.overlay.as_ref().and_then(|o| o.finder.as_ref()) else { return };
        let Some(hit) = value.parse::<usize>().ok().and_then(|i| state.hits.get(i)) else { return };
        let path = state.cwd.join(&hit.relative);
        let relative = hit.relative.clone();
        self.overlay = None;
        self.dirty = true;
        if view { self.request_file_view(path); } else { self.paste_path(&relative); }
    }
}

#[cfg(test)]
#[path = "../test/file_finder.rs"]
mod tests;
