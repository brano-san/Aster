use crate::app::{App, Effect, Pane};
use crate::panes::PaneId;
use crate::profile::Profile;
use std::cell::RefCell;
use std::sync::{Arc, OnceLock, Weak, atomic::{AtomicBool, AtomicU64, Ordering}};

const MISSING_FOLDER_TOAST: std::time::Duration = std::time::Duration::from_secs(8);

pub type Queue = Arc<dyn Fn(Work) + Send + Sync>;
pub type DeferredText = Box<dyn FnOnce() -> Option<String> + Send>;
pub type ClipboardQueue = Arc<dyn Fn(DeferredText) + Send + Sync>;

struct Request {
    number: u64,
    pane: PaneId,
    pid: u32,
    generation: u64,
    active: Arc<AtomicBool>,
    terminal: Weak<aster_vt::FairMutex<aster_vt::Terminal>>,
    started: AtomicBool,
    repeat: AtomicBool,
    answer: OnceLock<Option<String>>,
}

#[derive(Clone)]
pub(crate) struct Lookup(Arc<Request>);

impl PartialEq for Lookup {
    fn eq(&self, other: &Self) -> bool { self.0.number == other.0.number }
}

impl std::fmt::Debug for Lookup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Lookup").field(&self.0.number).field(&self.0.pane).field(&self.0.pid).field(&self.0.generation).finish()
    }
}

pub struct Work(Lookup);

impl Work {
    pub fn run(self, probe: impl FnOnce(u32) -> Option<String>) {
        let request = &self.0;
        request.0.started.store(true, Ordering::Release);
        let dir = if request.active() && request.reported().is_none() { probe(request.0.pid) } else { None };
        let _ = request.0.answer.set(request.reported().or(dir));
    }
}

impl Drop for Work {
    fn drop(&mut self) { let _ = self.0.0.answer.set(None); }
}

impl Lookup {
    fn active(&self) -> bool { self.0.active.load(Ordering::Acquire) }

    fn reported(&self) -> Option<String> {
        self.0.terminal.upgrade()?.lock().reported_cwd().map(str::to_owned)
    }

    pub(crate) fn ready(&self) -> bool {
        self.0.answer.get().is_some() || !self.active() || self.reported().is_some()
    }

    pub(crate) fn folder(&self) -> Option<String> {
        if !self.active() { return None; }
        self.reported().or_else(|| self.0.answer.get().cloned().flatten())
    }
}

#[derive(Default)]
pub(crate) struct Folder {
    lifetime: Arc<()>,
    current: RefCell<Option<Lookup>>,
    applied: u64,
    cached: Option<String>,
    observed: Option<(u64, u64)>,
    next: Option<std::time::Instant>,
    pub(crate) due: Option<std::time::Instant>,
    pub(crate) inherited: Option<Lookup>,
    pub(crate) named: bool,
    copy: Option<Lookup>,
}

impl Folder {
    pub(crate) fn reset(&mut self) {
        if let Some(last) = self.current.get_mut() { last.0.active.store(false, Ordering::Release); }
        *self = Self::default();
    }

    pub(crate) fn cached(&self) -> Option<&str> { self.cached.as_deref() }
}

impl Pane {
    fn start_lookup(&self, pane: PaneId, queue: &Queue, fresh: bool) -> Option<Lookup> {
        if let Some(inherited) = &self.folder.inherited { return Some(inherited.clone()); }
        let pid = self.cwd_probe_pid()?;
        if self.terminal.lock().reported_cwd().is_some() { return None; }
        let mut current = self.folder.current.borrow_mut();
        let same = current.as_ref().filter(|last| last.0.pid == pid && last.0.generation == self.generation);
        if let Some(last) = same {
            if !last.0.started.load(Ordering::Acquire) { return Some(last.clone()); }
            if !fresh && !last.ready() {
                last.0.repeat.store(true, Ordering::Relaxed);
                return Some(last.clone());
            }
        }
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let request = Lookup(Arc::new(Request {
            number: NEXT.fetch_add(1, Ordering::Relaxed), pane, pid, generation: self.generation,
            active: same.map_or_else(|| Arc::new(AtomicBool::new(true)), |last| last.0.active.clone()),
            terminal: Arc::downgrade(&self.terminal), started: AtomicBool::new(false), repeat: AtomicBool::new(false), answer: OnceLock::new(),
        }));
        *current = Some(request.clone());
        queue(Work(request.clone()));
        Some(request)
    }

    pub(crate) fn known_folder(&self) -> Option<String> {
        let term = self.terminal.lock();
        term.reported_cwd().or(self.folder.cached()).or(term.cwd()).map(str::to_owned)
    }

    pub(crate) fn prepare_folder(&mut self, home: &Option<String>) -> bool {
        let Some(lookup) = &self.folder.inherited else { return true };
        if !lookup.ready() { return false; }
        let lookup = self.folder.inherited.take().unwrap();
        if let (Some(dir), Some(launch)) = (lookup.folder(), &mut self.pending) {
            (launch.args, launch.cwd) = crate::app::inherit_cwd(&self.profile, Some(dir.clone()), home.clone());
            if let Some(task) = &mut self.task_launch { task.cwd.clone_from(&launch.cwd); }
            let mut terminal = self.terminal.lock();
            if terminal.reported_cwd().is_none() { terminal.set_cwd(Some(dir)); }
        }
        true
    }
}

impl App {
    pub fn set_folder_queue(&mut self, queue: Queue) { self.folder_queue = Some(queue); }

    pub fn set_clipboard_queue(&mut self, queue: Option<ClipboardQueue>) { self.clipboard_queue = queue; }

    pub(crate) fn folder_lookup(&self, pane: PaneId) -> Option<Lookup> {
        self.panes.get(&pane)?.start_lookup(pane, self.folder_queue.as_ref()?, true)
    }

    pub(crate) fn inherited_folder(&self, profile: &Profile) -> (Option<String>, Option<Lookup>) {
        if profile.layout.is_some() { return (None, None); }
        let Some(id) = self.focused_pane() else { return (None, None) };
        let Some(source) = self.panes.get(&id) else { return (None, None) };
        if profile.ssh.is_some() && (source.profile.ssh != profile.ssh || source.profile.ssh_options != profile.ssh_options) {
            return (None, None);
        }
        let lookup = if profile.is_local() { self.folder_lookup(id) } else { None };
        let fallback = if lookup.is_some() { source.terminal.lock().cwd().map(str::to_owned) } else { source.known_folder() };
        (fallback, lookup)
    }

    pub fn open_folder(&mut self, dir: String) {
        let Some(profile) = self.default_profile() else { return };
        self.open_tab_at(profile, Some(dir));
        if let Some(pane) = self.focused_pane().and_then(|id| self.panes.get_mut(&id)) { pane.folder.named = true; }
    }

    pub fn start_folder_missing(&mut self, pane: PaneId, dir: &str) {
        let Some(p) = self.panes.get(&pane) else { return };
        if p.folder.named || p.profile.cwd.as_deref() == Some(dir) {
            self.toast(crate::i18n::tf("Folder not found: {path}. The shell started in another folder.", &[("path", dir)]), MISSING_FOLDER_TOAST);
        }
    }

    pub(crate) fn copy_current_folder(&mut self) {
        let Some(id) = self.focused_pane() else { return };
        if let Some(request) = self.folder_lookup(id) {
            if let Some(queue) = &self.clipboard_queue {
                let pane = &self.panes[&id];
                let lifetime = Arc::downgrade(&pane.folder.lifetime);
                let fallback = pane.known_folder().or_else(|| pane.profile.cwd.clone());
                let patterns = self.output_patterns();
                queue(Box::new(move || {
                    request.0.answer.wait();
                    let _live = lifetime.upgrade()?;
                    let dir = request.folder().or(fallback)?;
                    Some(crate::secret_mask::copy(&patterns, &dir))
                }));
            } else {
                self.panes.get_mut(&id).unwrap().folder.copy = Some(request);
            }
        } else if let Some(dir) = self.pane_cwd(id).or_else(|| self.panes.get(&id)?.profile.cwd.clone()) {
            self.push(Effect::SetClipboard(self.redact_output(dir)));
        }
    }

    pub(crate) fn poll_folders(&mut self) {
        let mut changed = Vec::new();
        let mut copies = Vec::new();
        let now = self.clock();
        for (&id, pane) in &mut self.panes {
            if pane.folder.inherited.is_some() && pane.prepare_folder(&self.home) { self.dirty = true; }
            let pid = pane.cwd_probe_pid();
            if let Some(request) = pane.folder.current.get_mut().as_ref().filter(|r| r.0.number != pane.folder.applied && r.ready()) {
                pane.folder.applied = request.0.number;
                if pid == Some(request.0.pid) && pane.generation == request.0.generation {
                    let dir = request.0.answer.get().cloned().flatten();
                    let reported = pane.terminal.lock().reported_cwd().is_some();
                    if !reported && request.0.repeat.load(Ordering::Relaxed) {
                        if let Some(queue) = &self.folder_queue {
                            pane.folder.next = Some(now + std::time::Duration::from_millis(500));
                            pane.start_lookup(id, queue, true);
                        }
                    } else {
                        if reported || pane.folder.cached != dir { changed.push(id); }
                        pane.folder.cached = if reported { None } else { dir };
                    }
                }
            }
            if let Some(request) = pane.folder.copy.take_if(|r| r.ready()) {
                if let Some(dir) = request.folder().or_else(|| pane.known_folder()).or_else(|| pane.profile.cwd.clone()) {
                    copies.push(dir);
                }
            }
        }
        for &id in &changed { self.refresh_pane_rule(id, true); }
        if !changed.is_empty() { self.update_tab_picks(&changed); }
        for dir in copies { self.push(Effect::SetClipboard(self.redact_output(dir))); }
    }

    pub(crate) fn observe_folder(&mut self, pane: PaneId) {
        self.observe_folder_at(pane, self.clock());
    }

    fn observe_folder_at(&mut self, pane: PaneId, now: std::time::Instant) {
        let Some(queue) = &self.folder_queue else { return };
        let Some(p) = self.panes.get_mut(&pane) else { return };
        if p.cwd_probe_pid().is_none() { return; }
        let seq = {
            let term = p.terminal.lock();
            if term.reported_cwd().is_some() {
                p.folder.due = None;
                p.folder.observed = None;
                return;
            }
            (term.output_seq(), p.command_seq)
        };
        if p.folder.observed == Some(seq) { return; }
        if p.folder.observed.is_some_and(|(_, cmd)| cmd == seq.1) && p.folder.next.is_some_and(|next| next > now) {
            if let Some(due) = p.folder.next.filter(|_| p.folder.due.is_none()) {
                p.folder.due = Some(due);
                self.arm_timer(now, due);
            }
            return;
        }
        p.folder.observed = Some(seq);
        p.folder.due = None;
        p.folder.next = Some(now + std::time::Duration::from_millis(500));
        p.start_lookup(pane, queue, false);
    }

    pub(crate) fn poll_folder_timers(&mut self, now: std::time::Instant) {
        let due: Vec<_> = self.panes.iter_mut().filter_map(|(&id, p)| p.folder.due.take_if(|t| *t <= now).map(|_| id)).collect();
        for id in due {
            if self.wants_git(id) || self.workspace_dirs.contains(&id) { self.observe_folder_at(id, now); }
        }
    }
}

#[cfg(test)]
#[path = "../test/folders.rs"]
mod tests;
