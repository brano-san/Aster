use super::{clipped, hashed, Action, Node, NodeId, Role, ROOT};
use crate::app::App;
use crate::i18n::t;
use crate::input::{Event, MouseButton};
use crate::panes::PaneId;
use crate::pointer::Owner;
use aster_gfx::render::Rect;
use std::time::Instant;

#[derive(Clone, Copy, Hash)]
enum Part {
    Dialog,
    List,
    Rename,
    Item(u64),
}

#[derive(Clone, Copy)]
pub(super) struct Layer {
    owner: Owner,
    opened: Option<Instant>,
}

impl Layer {
    pub(super) fn new(owner: Owner, opened: Option<Instant>) -> Self { Self { owner, opened } }

    fn id(self, part: Part) -> NodeId { hashed(12, (self.owner as u8, self.opened, part)) }

    fn position(self, id: NodeId, count: usize) -> Option<usize> { (0..count).find(|item| self.id(Part::Item(*item as u64)) == id) }

    pub(super) fn dialog(self, nodes: &mut Vec<Node>, name: &str, bounds: Rect) -> NodeId {
        let mut node = Node::new(self.id(Part::Dialog), Some(ROOT), Role::Dialog, name, bounds);
        node.focusable = true;
        let id = node.id;
        nodes.push(node);
        id
    }

    fn list(self, nodes: &mut Vec<Node>, name: &str, bounds: Rect) -> NodeId {
        let node = Node::new(self.id(Part::List), Some(self.id(Part::Dialog)), Role::List, name, bounds);
        let id = node.id;
        nodes.push(node);
        id
    }

    fn item(self, nodes: &mut Vec<Node>, parent: NodeId, item: u64, name: &str, bounds: Rect, selected: bool) -> NodeId {
        let mut node = Node::new(self.id(Part::Item(item)), Some(parent), Role::ListItem, name, bounds);
        node.selected = selected;
        node.invokable = true;
        node.focusable = true;
        let id = node.id;
        nodes.push(node);
        id
    }
}

impl App {
    pub(super) fn accessible_layer(&mut self, nodes: &mut Vec<Node>, window: Rect) -> Option<NodeId> {
        let owner = self.top_layer();
        let content = clipped(self.chrome.content, window);
        let named = |nodes: &mut Vec<Node>, opened, name: &str, bounds| Some(Layer::new(owner, opened).dialog(nodes, name, clipped(bounds, window)));
        match owner {
            Owner::Base => {
                self.accessible_tabs(nodes, window);
                if let Some(focus) = self.accessible_rename(nodes, window) { return Some(focus); }
                if self.settings.is_some() { return named(nodes, None, t("Settings"), content); }
                if self.files.is_some() { return named(nodes, None, t("Remote files"), content); }
                self.accessible_content(nodes, window)
            }
            Owner::Authentication => {
                self.accessible_tabs(nodes, window);
                self.accessible_authentication(nodes, window)
            }
            Owner::Switcher => self.accessible_switcher(nodes, window),
            Owner::Menu => self.accessible_menu(nodes, window),
            Owner::Vault => {
                let dialog = self.vault_prompt.as_ref()?;
                let layout = crate::vault_settings::vault_layout(self.chrome.content, self.ui(), dialog, false);
                named(nodes, Some(dialog.opened_at), dialog.kind.title(), layout.frame)
            }
            Owner::Close => self.accessible_close(nodes, window),
            Owner::PasteEditor => {
                let editor = self.paste_editor.as_ref()?;
                named(nodes, None, editor.title(), editor.layout(self.chrome.content, self.ui()).frame)
            }
            Owner::Paste => self.accessible_paste(nodes, window),
            Owner::Overview => self.accessible_overview(nodes, window),
            Owner::Forward => {
                let geo = self.ssh_forward_form.as_ref()?.geometry(self.chrome.content, self.ui());
                named(nodes, None, t("Add port forward"), geo.frame)
            }
            Owner::Overlay => self.accessible_overlay(nodes, self.overlay.as_ref()?, window),
            Owner::Quick => {
                let quick = self.quick_selection.as_ref()?;
                let name = if quick.open { t("Quick open from output") } else { t("Quick select from output") };
                named(nodes, None, name, self.accessible_pane_bounds(quick.pane)?)
            }
            Owner::Transfers => {
                self.accessible_tabs(nodes, window);
                named(nodes, None, t("SFTP transfers"), self.global_transfer_geometry()?.frame)
            }
            Owner::Settings | Owner::ProfileChoice | Owner::Choice => named(nodes, None, t("Settings"), content),
            Owner::Rewind => named(nodes, None, t("Rewind screen"), self.accessible_pane_bounds(self.rewind.as_ref()?.pane)?),
        }
    }

    fn accessible_pane_bounds(&self, pane: PaneId) -> Option<Rect> {
        let (_, rect) = self.layout.panes.iter().find(|(id, _)| *id == pane)?;
        Some(self.pane_terminal_rect(pane, *rect))
    }

    fn accessible_rename(&self, nodes: &mut Vec<Node>, window: Rect) -> Option<NodeId> {
        let (name, text, bounds) = if let Some(edit) = &self.rename {
            (t("Rename tab"), &edit.text, self.chrome.tabs.get(edit.tab)?.rect)
        } else {
            let edit = self.pane_rename.as_ref()?;
            let (pane, rect) = self.layout.panes.iter().find(|(id, _)| *id == edit.pane)?;
            (t("Rename pane"), &edit.text, self.pane_header(*pane, *rect))
        };
        let id = Layer::new(Owner::Base, None).id(Part::Rename);
        nodes.push(Node::edit(id, ROOT, name, clipped(bounds, window), text, self.accessible_positions(text)));
        Some(id)
    }

    fn accessible_authentication(&self, nodes: &mut Vec<Node>, window: Rect) -> Option<NodeId> {
        let pane = self.focused_pane()?;
        let bounds = self.accessible_pane_bounds(pane)?;
        let (opened, name, frame) = if let Some(panel) = self.ssh_host_keys.get(&pane) {
            (panel.opened_at, panel.title(), panel.geometry(bounds, self.ui()).frame)
        } else {
            let panel = self.ssh_auth.get(&pane)?;
            (panel.opened_at, t("SSH authentication"), panel.geometry(bounds, self.ui()).frame)
        };
        Some(Layer::new(Owner::Authentication, Some(opened)).dialog(nodes, name, clipped(frame, window)))
    }

    fn accessible_switcher(&self, nodes: &mut Vec<Node>, window: Rect) -> Option<NodeId> {
        let (frame, rows) = self.mru_layout()?;
        let layer = Layer::new(Owner::Switcher, None);
        let name = t("Switch tabs in order of recent use");
        let mut focus = layer.dialog(nodes, name, clipped(frame, window));
        let list = layer.list(nodes, name, clipped(frame, window));
        for (tab, rect, selected) in rows {
            let mut node = Node::new(layer.id(Part::Item(self.tabs[tab].key)), Some(list), Role::ListItem, self.tab_title(tab), clipped(rect, window));
            node.selected = selected;
            node.focusable = selected;
            if selected { focus = node.id; }
            nodes.push(node);
        }
        Some(focus)
    }

    fn accessible_menu(&self, nodes: &mut Vec<Node>, window: Rect) -> Option<NodeId> {
        let menu = self.menu.as_ref()?;
        let geo = self.menu_geometry()?;
        let layer = Layer::new(Owner::Menu, Some(menu.opened_at));
        let name = t("Context menu");
        let mut focus = layer.dialog(nodes, name, clipped(geo.frame, window));
        let list = layer.list(nodes, name, clipped(geo.frame, window));
        for (i, rect) in geo.rows {
            let entry = &menu.entries[i];
            let selected = menu.selected == Some(i);
            let id = layer.item(nodes, list, i as u64, entry.shown_label(), clipped(rect, window), selected);
            if selected { focus = id; }
            if !menu.enabled(i) {
                let node = nodes.last_mut().expect("menu item");
                node.invokable = false;
                node.focusable = false;
            }
        }
        Some(focus)
    }

    fn accessible_close(&self, nodes: &mut Vec<Node>, window: Rect) -> Option<NodeId> {
        let confirm = self.close_confirm.as_ref()?;
        let geo = self.close_geometry()?;
        let layer = Layer::new(Owner::Close, Some(confirm.opened_at));
        let name = self.close_heading(confirm);
        let mut focus = layer.dialog(nodes, name, clipped(geo.frame, window));
        let list = layer.list(nodes, name, clipped(geo.frame, window));
        for (i, rect) in geo.buttons.iter().enumerate().filter(|(i, _)| self.close_button_shown(*i)) {
            let chosen = self.close_button_chosen(confirm, i);
            let id = layer.item(nodes, list, i as u64, confirm.button_label(i), clipped(*rect, window), chosen);
            if chosen { focus = id; }
        }
        Some(focus)
    }

    fn accessible_paste(&self, nodes: &mut Vec<Node>, window: Rect) -> Option<NodeId> {
        let confirm = self.paste_confirm.as_ref()?;
        let geo = self.paste_geometry()?;
        let layer = Layer::new(Owner::Paste, Some(confirm.opened_at));
        let name = confirm.title();
        let mut focus = layer.dialog(nodes, &name, clipped(geo.frame, window));
        let list = layer.list(nodes, &name, clipped(geo.frame, window));
        for (i, (rect, button)) in geo.buttons.iter().zip(confirm.buttons).enumerate() {
            let chosen = confirm.button == i;
            let id = layer.item(nodes, list, i as u64, button.label(), clipped(*rect, window), chosen);
            if chosen { focus = id; }
        }
        Some(focus)
    }

    fn accessible_overview(&self, nodes: &mut Vec<Node>, window: Rect) -> Option<NodeId> {
        let selected = self.overview?;
        let layer = Layer::new(Owner::Overview, None);
        let name = t("Pane overview");
        let mut focus = layer.dialog(nodes, name, window);
        let list = layer.list(nodes, name, window);
        for card in self.overview_cards().1 {
            let id = layer.item(nodes, list, card.pane, &card.title, clipped(card.rect, window), card.pane == selected);
            if card.pane == selected { focus = id; }
        }
        Some(focus)
    }

    pub(super) fn activate_layer_node(&mut self, id: NodeId, action: &Action) {
        let owner = self.top_layer();
        self.sync_prompt_guard();
        if self.prompt_guarded(owner) { return; }
        match owner {
            Owner::Base | Owner::Authentication | Owner::Transfers => return self.activate_base_node(id, action),
            Owner::Overlay => return self.activate_overlay_node(id, action),
            _ => {}
        }
        let mut nodes = Vec::new();
        self.accessible_layer(&mut nodes, Rect::new(0.0, 0.0, self.size.0, self.size.1));
        let Some(node) = nodes.into_iter().find(|node| node.id == id) else { return };
        if matches!(action, Action::Invoke(_)) {
            if node.invokable { self.invoke_layer_node(owner, &node); }
        } else if node.focusable {
            self.focus_layer_node(owner, id);
        }
        self.dirty = true;
    }

    fn invoke_layer_node(&mut self, owner: Owner, node: &Node) {
        if owner == Owner::Overview {
            let layer = Layer::new(owner, None);
            let card = self.overview_cards().1.into_iter().find(|card| layer.id(Part::Item(card.pane)) == node.id);
            if let Some(card) = card { self.open_overview_card(&card); }
        } else {
            self.press_accessible(node.bounds);
        }
    }

    fn press_accessible(&mut self, bounds: Rect) {
        if bounds.w <= 0.0 || bounds.h <= 0.0 { return; }
        let mouse = self.mouse;
        self.route_pointer(&Event::MouseDown { x: bounds.x + bounds.w / 2.0, y: bounds.y + bounds.h / 2.0, button: MouseButton::Left, clicks: 1 });
        self.primary_field_up();
        self.mouse = mouse;
    }

    fn focus_layer_node(&mut self, owner: Owner, id: NodeId) {
        match owner {
            Owner::Menu => if let Some(menu) = &mut self.menu {
                let entry = Layer::new(owner, Some(menu.opened_at)).position(id, menu.entries.len());
                if entry.is_some() { menu.selected = entry; }
            },
            Owner::Close => if let Some(confirm) = &mut self.close_confirm {
                confirm.button = Layer::new(owner, Some(confirm.opened_at)).position(id, crate::close::BUTTONS.len()).unwrap_or(confirm.button);
            },
            Owner::Paste => if let Some(confirm) = &mut self.paste_confirm {
                confirm.button = Layer::new(owner, Some(confirm.opened_at)).position(id, confirm.buttons.len()).unwrap_or(confirm.button);
            },
            Owner::Overview => {
                let layer = Layer::new(owner, None);
                let card = self.overview_cards().1.into_iter().find(|card| layer.id(Part::Item(card.pane)) == id);
                self.overview = card.map(|card| card.pane).or(self.overview);
            }
            Owner::Base | Owner::Switcher | Owner::Vault | Owner::PasteEditor | Owner::Forward | Owner::Overlay | Owner::Quick | Owner::Transfers
                | Owner::Settings | Owner::ProfileChoice | Owner::Choice | Owner::Rewind | Owner::Authentication => {}
        }
    }
}
