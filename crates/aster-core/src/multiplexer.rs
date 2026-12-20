use crate::app::{App, Effect, Shared, Tab};
use crate::panes::{Axis, Node, PaneId};
use aster_vt::multiplexer::{self, Event, Layout};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak, atomic::{AtomicUsize, Ordering}, mpsc::{sync_channel, SyncSender}};

const OUTPUT_BYTES: usize = 4 * 1024 * 1024;
const OUTPUT_MESSAGES: usize = 256;

struct Chunk {
    terminal: Weak<aster_vt::FairMutex<aster_vt::Terminal>>,
    data: Box<[u8]>,
}

struct Output {
    sender: SyncSender<Chunk>,
    bytes: Arc<AtomicUsize>,
    warned: bool,
}

fn drain_output(rx: std::sync::mpsc::Receiver<Chunk>, bytes: &AtomicUsize, wake: impl Fn()) {
    let mut timers = Vec::<aster_vt::SyncDeadline>::new();
    loop {
        let now = std::time::Instant::now();
        timers.retain_mut(|timer| timer.service(Some(now), &wake));
        let first = if let Some(at) = timers.iter().map(aster_vt::SyncDeadline::at).min() {
            match rx.recv_timeout(at.saturating_duration_since(std::time::Instant::now())) {
                Ok(chunk) => chunk,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        } else if let Ok(chunk) = rx.recv() { chunk } else { break };
        let mut changed = false;
        let mut total = 0;
        for chunk in std::iter::once(first).chain(rx.try_iter()).take(32) {
            if let Some(terminal) = chunk.terminal.upgrade() {
                if let Some(timer) = aster_vt::Terminal::feed_live(&terminal, &chunk.data, |_,_| {}) {
                    timers.push(timer);
                }
                changed = true;
            }
            total += chunk.data.len();
            bytes.fetch_sub(chunk.data.len(), Ordering::Relaxed);
            if total >= 64 * 1024 { break; }
        }
        if changed { wake(); }
    }
    for mut timer in timers { timer.service(None, &wake); }
}

impl Output {
    fn send(&mut self, terminal: &Shared, data: Vec<u8>) -> bool {
        let len = data.len();
        if len <= OUTPUT_BYTES - self.bytes.load(Ordering::Relaxed) {
            self.bytes.fetch_add(len, Ordering::Relaxed);
            let chunk = Chunk { terminal: Arc::downgrade(terminal), data: data.into_boxed_slice() };
            if self.sender.try_send(chunk).is_ok() {
                self.warned = false;
                return false;
            }
            self.bytes.fetch_sub(len, Ordering::Relaxed);
        }
        !std::mem::replace(&mut self.warned, true)
    }
}

#[derive(Default)]
pub(crate) struct Groups {
    groups: HashMap<PaneId,Group>,
    entered: HashMap<PaneId,std::time::Instant>,
    pub(crate) routes: HashMap<PaneId,(PaneId,u32)>,
}

fn distinct(tree: &Layout, seen: &mut HashSet<u32>) -> bool {
    match tree {
        Layout::Pane(id) => seen.insert(*id),
        Layout::Split { a, b, .. } => distinct(a, seen) && distinct(b, seen),
    }
}

struct Group {
    windows: HashMap<u32,u64>,
    names: HashMap<u32,String>,
    leaves: HashMap<u32,PaneId>,
    waiting: HashMap<u32,Vec<u8>>,
    waiting_bytes: usize,
    output: Output,
    size: Option<(usize,usize)>,
    listing: bool,
    token: u64,
    verified: bool,
    successful_listing: bool,
    warned: bool,
    truncated: bool,
    queued: HashSet<u32>,
    relist: bool,
    found: Vec<(u32, Layout, String)>,
}

impl App {
    pub(crate) fn mux_owns_pane(&self, pane: PaneId) -> bool {
        self.multiplexers.groups.contains_key(&pane) || self.multiplexers.routes.contains_key(&pane)
    }

    pub(crate) fn mux_source(&self,pane: PaneId) -> Option<PaneId> {
        self.multiplexers.routes.get(&pane).map(|p| p.0).or_else(|| self.multiplexers.groups.get(&pane).is_some_and(|g| g.verified).then_some(pane))
    }

    pub(crate) fn mux_event(&mut self,source: PaneId,event: Event) {
        if event == Event::Enter {
            if self.multiplexers.routes.contains_key(&source) { return; }
            let now = std::time::Instant::now();
            let entered = &mut self.multiplexers.entered;
            entered.retain(|_,time| now.duration_since(*time) < std::time::Duration::from_secs(5));
            if entered.contains_key(&source) { return; }
            entered.insert(source,now);
            if let Some(group) = self.multiplexers.groups.get_mut(&source) {
                group.truncated = false;
                use std::hash::BuildHasher;
                group.token = std::collections::hash_map::RandomState::new().hash_one(source);
                group.listing = true;
                group.verified = false;
                group.successful_listing = false;
                group.found.clear();
                group.queued.clear();
                group.relist = false;
                self.effects.push(Effect::Write {pane:source,origin:None,bytes:multiplexer::list(group.token)});
                return;
            }
            let (sender, rx) = sync_channel::<Chunk>(OUTPUT_MESSAGES);
            let bytes = Arc::new(AtomicUsize::new(0));
            let output = Output { sender, bytes: bytes.clone(), warned: false };
            let wake = self.wake.clone();
            if std::thread::Builder::new().name("aster-control-output".into()).spawn(move || {
                drain_output(rx, &bytes, || wake());
            }).is_err() { return; }
            use std::hash::BuildHasher;
            let token = std::collections::hash_map::RandomState::new().hash_one(source);
            self.multiplexers.groups.insert(source,Group { windows: Default::default(),names: Default::default(),leaves: Default::default(),waiting: Default::default(),waiting_bytes:0,output,size:None,listing:true,token,verified:false,successful_listing:false,warned:false,truncated:false,queued:Default::default(),relist:false,found:Vec::new() });
            self.effects.push(Effect::Write {pane:source,origin:None,bytes:multiplexer::list(token)});
            return;
        }
        if let Event::Output(remote, bytes) = event {
            let Some(group) = self.multiplexers.groups.get_mut(&source).filter(|g| g.verified) else { return };
            if let Some(pane) = group.leaves.get(&remote).and_then(|id| self.panes.get(id)) {
                if group.output.send(&pane.terminal, bytes) { self.mux_output_skipped(); }
            } else if group.waiting_bytes.saturating_add(bytes.len()) <= OUTPUT_BYTES && group.waiting.len() < OUTPUT_MESSAGES {
                group.waiting_bytes += bytes.len();
                group.waiting.entry(remote).or_default().extend(bytes);
            }
            return;
        }
        let Some(mut group) = self.multiplexers.groups.remove(&source) else { return };
        match event {
            Event::Enter => {}
            Event::Exit => {
                if group.successful_listing { self.multiplexers.entered.remove(&source); }
                self.effects.retain(|e| !matches!(e,Effect::Write {pane,..} if *pane == source || self.multiplexers.routes.get(pane).is_some_and(|p| p.0 == source)));
                let windows: Vec<_> = group.windows.values().copied().collect();
                for tab in windows { self.remove_mux_tab(tab); }
                for pane in group.leaves.values() { self.multiplexers.routes.remove(pane); }
                if let Some(i) = self.tabs.iter().position(|t| t.root.contains(source)) { self.activate(i); }
                self.dirty = true;
                return;
            }
            Event::ListStart(token) if token == group.token => {
                group.listing = true;
                group.found.clear();
                group.truncated = false;
            }
            Event::Listed(token,window,tree,name) if group.token == token && (group.listing || !group.verified) => {
                group.listing = true;
                if group.found.len() < 32 { group.found.push((window,tree,name)); }
                else {
                    group.truncated = true;
                    if !group.warned {
                        self.toast(crate::i18n::t("Multiplexer window or pane limit reached").into(),crate::app::TOAST);
                        group.warned = true;
                    }
                }
            }
            Event::ListEnd(token,success) if group.listing && token.is_none_or(|t| t == group.token) => {
                group.listing = false;
                let found = std::mem::take(&mut group.found);
                let complete = !std::mem::take(&mut group.truncated) && success && token == Some(group.token);
                group.successful_listing |= success && token == Some(group.token);
                if !found.is_empty() || group.verified && complete {
                    self.mux_listing(source, &mut group, found, complete);
                    group.verified |= !group.windows.is_empty();
                }
                let again = std::mem::take(&mut group.relist) || group.queued.iter().any(|id| !group.windows.contains_key(id));
                group.queued.clear();
                if again && group.verified { self.mux_list(source,&mut group); }
            }
            Event::ListStart(_) | Event::ListEnd(..) | Event::Listed(..) => {}
            _ if !group.verified => {}
            Event::Window(_) | Event::Session => {
                if !group.listing { self.mux_list(source,&mut group); }
                else if let Event::Window(id) = event { if group.queued.len() < 32 { group.queued.insert(id); } }
                else { group.relist = true; }
            }
            Event::Closed(window) => {
                if let Some(key) = group.windows.remove(&window) { self.remove_mux_tab(key); }
                group.names.remove(&window);
                group.leaves.retain(|_,p| self.panes.contains_key(p));
            }
            Event::Name(window,name) => {
                if group.names.len() < 1024 || group.names.contains_key(&window) {
                    if let Some(key) = group.windows.get(&window) {
                        if let Some(t) = self.tabs.iter_mut().chain(self.workspaces.iter_mut().flat_map(|w| &mut w.tabs)).find(|t| t.key == *key) { t.title = Some(name.clone()); }
                    }
                    group.names.insert(window,name);
                }
            }
            Event::Tree(window,tree) => {
                self.mux_layout(source, &mut group, window, &tree, None, false);
            }
            Event::Output(..) => unreachable!(),
        }
        self.multiplexers.groups.insert(source,group);
        self.dirty = true;
    }

    fn mux_output_skipped(&mut self) {
        self.toast(crate::i18n::t("Some multiplexer output was skipped").into(), crate::app::TOAST);
    }

    fn mux_list(&mut self, source: PaneId, group: &mut Group) {
        group.listing = true;
        let mut bytes = format!("display-message -p 'ASTER-LIST {}'\n",group.token).into_bytes();
        bytes.extend(multiplexer::list(group.token));
        self.effects.push(Effect::Write {pane:source,origin:None,bytes});
    }

    fn mux_listing(&mut self, source: PaneId, group: &mut Group, found: Vec<(u32, Layout, String)>, complete: bool) {
        let mut windows = HashSet::new();
        let mut members = HashSet::new();
        if complete && !found.iter().all(|(id, tree, _)| windows.insert(*id) && distinct(tree, &mut members)) { return; }
        let complete = complete && members.len() <= 64;
        for (window, tree, name) in found {
            self.mux_layout(source, group, window, &tree, Some(name), complete);
        }
        if !complete { return; }
        group.names.retain(|id, _| windows.contains(id));
        group.windows.retain(|id, key| {
            if windows.contains(id) { return true; }
            if let Some(i) = self.tabs.iter().position(|t| t.key == *key) {
                self.tabs.remove(i);
                self.mru.remove(*key);
                self.after_tab_removed(i);
            } else if let Some((space, index)) = self.workspaces.iter_mut().find_map(|space| {
                let index = space.tabs.iter().position(|t| t.key == *key)?;
                Some((space, index))
            }) {
                space.tabs.remove(index);
                space.mru.remove(*key);
                space.active = space.active.saturating_sub(usize::from(index < space.active)).min(space.tabs.len().saturating_sub(1));
            }
            false
        });
        group.leaves.retain(|remote, pane| {
            if members.contains(remote) { return true; }
            self.multiplexers.routes.remove(pane);
            self.release_pane(*pane);
            false
        });
    }

    fn mux_layout(&mut self, source: PaneId, group: &mut Group, window: u32, tree: &Layout, name: Option<String>, complete: bool) {
        fn build(tree: &Layout, leaf: &mut impl FnMut(u32)->PaneId) -> Node {
            match tree {
                Layout::Pane(id) => Node::Leaf(leaf(*id)),
                Layout::Split {horizontal,first,total,a,b} => Node::Split { axis: if *horizontal {Axis::Horizontal} else {Axis::Vertical},ratio:*first as f32 / total.saturating_sub(1).max(1) as f32,expanded:None,a:Box::new(build(a,leaf)),b:Box::new(build(b,leaf)) },
            }
        }
        let mut members = HashSet::new();
        if !distinct(tree,&mut members) { return; }
        let existing = group.windows.get(&window).and_then(|key| self.all_tabs().find(|t| t.key == *key)).map(|t| t.root.panes()).unwrap_or_default();
        if !complete && members.iter().any(|remote| group.leaves.get(remote).is_some_and(|id| !existing.contains(id))) { return; }
        let other = group.leaves.values().filter(|p| !existing.contains(p)).count();
        if !complete && ((!group.windows.contains_key(&window) && group.windows.len() >= 32) || other + members.len() > 64) {
            if !group.warned {
                self.toast(crate::i18n::t("Multiplexer window or pane limit reached").into(),crate::app::TOAST);
                group.warned = true;
            }
            return;
        }
        let renamed = name.as_ref().is_some_and(|name| group.names.get(&window) != Some(name));
        if let Some(name) = name {
            if !group.names.contains_key(&window) && group.names.len() >= 1024 {
                if let Some(id) = group.names.keys().find(|id| !group.windows.contains_key(id)).copied() { group.names.remove(&id); }
            }
            group.names.insert(window, name);
        }
        let title = group.names.get(&window).cloned().unwrap_or_else(|| crate::i18n::tf("Multiplexer window {id}",&[("id",&window.to_string())]));
        let root = build(tree,&mut |remote| {
            if let Some(&pane) = group.leaves.get(&remote).filter(|p| self.panes.contains_key(p)) { return pane; }
            let pane = self.new_viewer(title.clone(),"");
            let p = self.panes.get_mut(&pane).unwrap();
            p.profile.viewer = false;
            p.exited = None;
            p.terminal.lock().multiplexer_integration = false;
            self.multiplexers.routes.insert(pane,(source,remote));
            group.leaves.insert(remote,pane);
            self.effects.push(Effect::Write {pane:source,origin:None,bytes:format!("display-message -p 'ASTER-CAPTURE %{remote}'\ncapture-pane -p -e -t %{remote}\ndisplay-message -p -t %{remote} 'ASTER-CURSOR %{remote} #{{cursor_x}} #{{cursor_y}}'\n").into_bytes()});
            if let Some(bytes) = group.waiting.remove(&remote) {
                group.waiting_bytes -= bytes.len();
                if group.output.send(&p.terminal, bytes) { self.mux_output_skipped(); }
            }
            pane
        });
        let panes = root.panes();
        if let Some(tab) = group.windows.get(&window).and_then(|k| self.tabs.iter_mut().chain(self.workspaces.iter_mut().flat_map(|w| &mut w.tabs)).find(|t| t.key == *k)) {
            if renamed { tab.title = Some(title); }
            let removed: Vec<_> = tab.root.panes().into_iter().filter(|p| !panes.contains(p)).collect();
            if !root.contains(tab.focus) { tab.focus = panes[0]; }
            tab.root = root;
            tab.zoomed = None;
            if complete { return; }
            for p in removed {
                if self.all_tabs().any(|t| t.root.contains(p)) { continue; }
                self.multiplexers.routes.remove(&p);
                self.release_pane(p);
                group.leaves.retain(|_,id| *id != p);
            }
        } else {
            let mut tab = Tab::new(root,panes[0]);
            tab.title = Some(title);
            group.windows.insert(window,tab.key);
            if let Some(space) = self.workspaces.iter_mut().find(|w| w.tabs.iter().any(|t| t.root.contains(source))) { space.tabs.push(tab); }
            else {
                let focus = self.focused_pane() == Some(source);
                self.tabs.push(tab);
                if focus { self.activate(self.tabs.len()-1); }
            }
        }
    }

    fn remove_mux_tab(&mut self, key: u64) {
        if let Some(i) = self.tabs.iter().position(|t| t.key == key) {
            for p in self.tabs[i].root.panes() { self.multiplexers.routes.remove(&p); }
            self.remove_tab(i);
        } else if let Some((w,i)) = self.workspaces.iter().enumerate().find_map(|(w,s)| Some((w,s.tabs.iter().position(|t| t.key == key)?))) {
            let space = &mut self.workspaces[w];
            let tab = space.tabs.remove(i);
            space.mru.remove(tab.key);
            space.active = space.active.saturating_sub(usize::from(i < space.active)).min(space.tabs.len().saturating_sub(1));
            for p in tab.root.panes() { self.multiplexers.routes.remove(&p); self.release_pane(p); }
        }
    }

    pub(crate) fn close_mux_window(&mut self,key: u64) -> bool {
        for (&source,group) in &self.multiplexers.groups {
            if let Some((&window,_)) = group.windows.iter().find(|(_,k)| **k == key) {
                self.effects.push(Effect::Write {pane:source,origin:None,bytes:format!("kill-window -t @{window}\n").into_bytes()});
                return true;
            }
        }
        false
    }

    pub(crate) fn mux_resize(&mut self, pane: PaneId, size: aster_vt::Size) -> bool {
        let Some(source) = self.mux_source(pane) else { return false };
        if let Some(group) = self.multiplexers.groups.get_mut(&source) {
            let dimensions = (size.cols,size.rows);
            if group.size != Some(dimensions) {
                group.size = Some(dimensions);
                self.effects.push(Effect::Write {pane:source,origin:None,bytes:format!("refresh-client -C {}x{}\n",size.cols,size.rows).into_bytes()});
            }
        }
        true
    }
}

#[cfg(test)]
#[path = "../test/multiplexer.rs"]
mod tests;
