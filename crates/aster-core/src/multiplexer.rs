use crate::app::{App, Effect, Shared, Tab};
use crate::panes::{Axis, Node, PaneId};
use aster_vt::multiplexer::{self, Event, Layout};
use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{channel, Sender};

#[derive(Default)]
pub(crate) struct Groups {
    groups: HashMap<PaneId,Group>,
    pub(crate) routes: HashMap<PaneId,(PaneId,u32)>,
}

struct Group {
    windows: HashMap<u32,u64>,
    names: HashMap<u32,String>,
    leaves: HashMap<u32,PaneId>,
    waiting: HashMap<u32,Vec<u8>>,
    waiting_bytes: usize,
    output: Sender<(Shared,Vec<u8>)>,
    size: Option<(usize,usize)>,
    listing: bool,
}

impl App {
    pub(crate) fn mux_source(&self,pane: PaneId) -> Option<PaneId> {
        self.multiplexers.routes.get(&pane).map(|p| p.0).or_else(|| self.multiplexers.groups.contains_key(&pane).then_some(pane))
    }

    pub(crate) fn mux_event(&mut self,source: PaneId,event: Event) {
        if event == Event::Enter {
            if self.multiplexers.routes.contains_key(&source) || self.multiplexers.groups.contains_key(&source) { return; }
            let (output,rx) = channel::<(Shared,Vec<u8>)>();
            let wake = self.wake.clone();
            if std::thread::Builder::new().name("aster-control-output".into()).spawn(move || {
                while let Ok((terminal,data)) = rx.recv() { terminal.lock().feed_session_output(&data); wake(); }
            }).is_err() { return; }
            self.multiplexers.groups.insert(source,Group { windows: Default::default(),names: Default::default(),leaves: Default::default(),waiting: Default::default(),waiting_bytes:0,output,size:None,listing:true });
            self.effects.push(Effect::Write {pane:source,bytes:multiplexer::LIST.to_vec()});
            return;
        }
        let Some(mut group) = self.multiplexers.groups.remove(&source) else { return };
        match event {
            Event::Enter => {}
            Event::Exit => {
                self.effects.retain(|e| !matches!(e,Effect::Write {pane,..} if *pane == source || self.multiplexers.routes.get(pane).is_some_and(|p| p.0 == source)));
                let windows: Vec<_> = group.windows.values().copied().collect();
                for tab in windows { self.remove_mux_tab(tab); }
                for pane in group.leaves.values() { self.multiplexers.routes.remove(pane); }
                if let Some(i) = self.tabs.iter().position(|t| t.root.contains(source)) { self.activate(i); }
                self.dirty = true;
                return;
            }
            Event::Window(_) | Event::Session => {
                if !group.listing { self.effects.push(Effect::Write {pane:source,bytes:multiplexer::LIST.to_vec()}); group.listing = true; }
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
                group.listing = false;
                if group.windows.len() < 256 || group.windows.contains_key(&window) { self.mux_layout(source,&mut group,window,&tree); }
            }
            Event::Output(remote,bytes) => {
                if let Some(terminal) = group.leaves.get(&remote).and_then(|p| self.terminal(*p)) {
                    let _ = group.output.send((terminal.clone(),bytes));
                } else if group.waiting_bytes.saturating_add(bytes.len()) <= 4*1024*1024 && group.waiting.len() < 256 {
                    group.waiting_bytes += bytes.len();
                    group.waiting.entry(remote).or_default().extend(bytes);
                }
            }
        }
        self.multiplexers.groups.insert(source,group);
        self.dirty = true;
    }

    fn mux_layout(&mut self,source: PaneId,group: &mut Group,window: u32,tree: &Layout) {
        fn build(tree: &Layout, leaf: &mut impl FnMut(u32)->PaneId) -> Node {
            match tree {
                Layout::Pane(id) => Node::Leaf(leaf(*id)),
                Layout::Split {horizontal,first,total,a,b} => Node::Split { axis: if *horizontal {Axis::Horizontal} else {Axis::Vertical},ratio:*first as f32 / total.saturating_sub(1).max(1) as f32,expanded:None,a:Box::new(build(a,leaf)),b:Box::new(build(b,leaf)) },
            }
        }
        fn distinct(tree: &Layout, seen: &mut HashSet<u32>) -> bool {
            match tree { Layout::Pane(id) => seen.insert(*id), Layout::Split {a,b,..} => distinct(a,seen) && distinct(b,seen) }
        }
        if !distinct(tree,&mut HashSet::new()) { return; }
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
            self.effects.push(Effect::Write {pane:source,bytes:format!("display-message -p 'ASTER-CAPTURE %{remote}'\ncapture-pane -p -e -t %{remote}\ndisplay-message -p -t %{remote} 'ASTER-CURSOR %{remote} #{{cursor_x}} #{{cursor_y}}'\n").into_bytes()});
            if let Some(bytes) = group.waiting.remove(&remote) {
                group.waiting_bytes -= bytes.len();
                let _ = group.output.send((p.terminal.clone(),bytes));
            }
            pane
        });
        let panes = root.panes();
        if let Some(tab) = group.windows.get(&window).and_then(|k| self.tabs.iter_mut().chain(self.workspaces.iter_mut().flat_map(|w| &mut w.tabs)).find(|t| t.key == *k)) {
            let removed: Vec<_> = tab.root.panes().into_iter().filter(|p| !panes.contains(p)).collect();
            if !root.contains(tab.focus) { tab.focus = panes[0]; }
            tab.root = root;
            tab.zoomed = None;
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
                self.effects.push(Effect::Write {pane:source,bytes:format!("kill-window -t @{window}\n").into_bytes()});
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
                self.effects.push(Effect::Write {pane:source,bytes:format!("refresh-client -C {}x{}\n",size.cols,size.rows).into_bytes()});
            }
        }
        true
    }
}
