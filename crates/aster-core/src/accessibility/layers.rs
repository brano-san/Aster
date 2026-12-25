use super::{clipped, hashed, Action, Node, NodeId, Role, ROOT};
use crate::app::App;
use crate::i18n::{t, tf};
use crate::input::{Event, MouseButton};
use crate::panes::PaneId;
use crate::pointer::Owner;
use crate::ssh_auth::{Focus, Row};
use crate::vault_settings::VaultDialog;
use aster_gfx::render::Rect;
use std::time::Instant;

#[derive(Clone, Copy, Hash)]
enum Part {
    Dialog,
    List,
    Rename,
    Item(u64),
    Button(u8),
}

#[derive(Clone, Copy, Hash)]
enum Notice {
    Config,
    Update,
}

impl Notice {
    fn id(self, opened: Instant, button: Option<usize>) -> NodeId { hashed(13, (self, opened, button)) }
}

const REMEMBER: Part = Part::Button(0);
const CONFIRM: Part = Part::Button(1);
const LEAVE: Part = Part::Button(2);
const REVEAL: Part = Part::Button(3);

#[derive(Clone, Copy)]
struct Layer {
    owner: Owner,
    opened: Option<Instant>,
}

impl Layer {
    fn new(owner: Owner, opened: Option<Instant>) -> Self { Self { owner, opened } }

    fn id(self, part: Part) -> NodeId { hashed(12, (self.owner as u8, self.opened, part)) }

    fn position(self, id: NodeId, count: usize) -> Option<usize> { (0..count).find(|item| self.id(Part::Item(*item as u64)) == id) }

    fn dialog(self, nodes: &mut Vec<Node>, name: &str, bounds: Rect, description: Vec<String>) -> NodeId {
        let mut node = Node::new(self.id(Part::Dialog), Some(ROOT), Role::Dialog, name, bounds);
        node.focusable = true;
        node.describe(description.join("\n"));
        let id = node.id;
        nodes.push(node);
        id
    }

    fn list(self, nodes: &mut Vec<Node>, name: &str, bounds: Rect) {
        nodes.push(Node::new(self.id(Part::List), Some(self.id(Part::Dialog)), Role::List, name, bounds));
    }

    fn add<'a>(self, nodes: &'a mut Vec<Node>, role: Role, part: Part, name: &str, bounds: Rect) -> &'a mut Node {
        let parent = self.id(if role == Role::ListItem { Part::List } else { Part::Dialog });
        let mut node = Node::new(self.id(part), Some(parent), role, name, bounds);
        node.invokable = role != Role::CheckBox;
        node.focusable = true;
        nodes.push(node);
        nodes.last_mut().expect("added node")
    }
}

fn more(count: usize) -> Option<String> { (count > 0).then(|| tf("and {count} more", &[("count", &count.to_string())])) }

impl App {
    pub(super) fn accessible_layer(&mut self, nodes: &mut Vec<Node>, window: Rect) -> Option<NodeId> {
        let owner = self.top_layer();
        let content = clipped(self.chrome.content, window);
        let named = |nodes: &mut Vec<Node>, name: &str, bounds| Some(Layer::new(owner, None).dialog(nodes, name, clipped(bounds, window), Vec::new()));
        match owner {
            Owner::Base => {
                self.accessible_tabs(nodes, window);
                let focus = if let Some(focus) = self.accessible_rename(nodes, window) {
                    Some(focus)
                } else if self.settings.is_some() {
                    self.accessible_settings(nodes, window)
                } else if self.files.is_some() {
                    named(nodes, t("Remote files"), content)
                } else {
                    self.accessible_content(nodes, window)
                };
                self.accessible_notices(nodes, window).or(focus)
            }
            Owner::Authentication => {
                self.accessible_tabs(nodes, window);
                self.accessible_authentication(nodes, window)
            }
            Owner::Switcher => self.accessible_switcher(nodes, window),
            Owner::Menu => self.accessible_menu(nodes, window),
            Owner::Vault => self.accessible_vault_dialog(nodes, window, owner, (self.vault_prompt.as_ref()?, self.chrome.content, false)),
            Owner::Close => self.accessible_close(nodes, window),
            Owner::PasteEditor => {
                let editor = self.paste_editor.as_ref()?;
                named(nodes, editor.title(), editor.layout(self.chrome.content, self.ui()).frame)
            }
            Owner::Paste => self.accessible_paste(nodes, window),
            Owner::Overview => self.accessible_overview(nodes, window),
            Owner::Forward => named(nodes, t("Add port forward"), self.ssh_forward_form.as_ref()?.geometry(self.chrome.content, self.ui()).frame),
            Owner::Overlay => self.accessible_overlay(nodes, self.overlay.as_ref()?, window),
            Owner::Quick => {
                let quick = self.quick_selection.as_ref()?;
                let name = if quick.open { t("Quick open from output") } else { t("Quick select from output") };
                named(nodes, name, self.accessible_pane_bounds(quick.pane)?)
            }
            Owner::Transfers => {
                self.accessible_tabs(nodes, window);
                named(nodes, t("SFTP transfers"), self.global_transfer_geometry()?.frame)
            }
            Owner::Choice => self.accessible_settings(nodes, window),
            Owner::Settings | Owner::ProfileChoice => {
                let page = self.settings.as_ref()?;
                let Some(dialog) = &page.vault_dialog else { return named(nodes, t("Settings"), content) };
                self.accessible_vault_dialog(nodes, window, owner, (dialog, self.presented_settings()?.page, page.vault.unlocked))
            }
            Owner::Rewind => named(nodes, t("Rewind screen"), self.accessible_pane_bounds(self.rewind.as_ref()?.pane)?),
        }
    }

    fn accessible_notices(&self, nodes: &mut Vec<Node>, window: Rect) -> Option<NodeId> {
        let config = self.shown_config_notice().zip(self.config_notice_geometry()).map(|(notice, geo)| {
            let buttons: Vec<_> = notice.buttons().iter().map(|button| button.label()).zip(geo.buttons).collect();
            (Notice::Config, notice.opened_at, notice.title().to_owned(), notice.text(), notice.focus, geo.frame, buttons)
        });
        let update = self.update_notice.as_ref().zip(self.update_geometry()).map(|(notice, geo)| {
            let notes = notice.notes_shown().then(|| crate::update::note_lines(&notice.release.notes)).unwrap_or_default();
            let description = [notice.status()].into_iter().chain(notes).collect::<Vec<_>>().join("\n");
            let buttons = geo.buttons.iter().map(|(button, rect)| (button.label(notice.notes_open), *rect)).collect();
            (Notice::Update, notice.opened_at, notice.title(), description, notice.focus, geo.frame, buttons)
        });
        let mut focused = None;
        for (kind, opened, title, description, focus, frame, buttons) in config.into_iter().chain(update) {
            let parent = kind.id(opened, None);
            let mut node = Node::new(parent, Some(ROOT), Role::Dialog, title, clipped(frame, window));
            node.describe(description);
            nodes.push(node);
            if focus.is_some() { focused = Some(parent); }
            let last = buttons.len().saturating_sub(1);
            for (i, (label, rect)) in buttons.into_iter().enumerate() {
                let mut node = Node::new(kind.id(opened, Some(i)), Some(parent), Role::Button, label, clipped(rect, window));
                node.focusable = true;
                node.invokable = true;
                if focus.is_some_and(|focus| focus.min(last) == i) { focused = Some(node.id); }
                nodes.push(node);
            }
        }
        focused
    }

    fn activate_notice_node(&mut self, id: NodeId, action: &Action) -> bool {
        let chosen = |kind: Notice, opened, count| (0..count).find(|&i| kind.id(opened, Some(i)) == id);
        let config = self.shown_config_notice().and_then(|notice| chosen(Notice::Config, notice.opened_at, notice.buttons().len()));
        let update = self.update_notice.as_ref().and_then(|notice| {
            let buttons = notice.buttons();
            chosen(Notice::Update, notice.opened_at, buttons.len()).map(|i| (i, buttons[i]))
        });
        match (config, update, action) {
            (Some(i), _, Action::Invoke(_)) => self.press_config_notice(i),
            (Some(i), _, Action::Focus(_)) => self.focus_config_notice(i),
            (_, Some((_, button)), Action::Invoke(_)) => self.press_update(button),
            (_, Some((i, _)), Action::Focus(_)) => self.focus_update_notice(i),
            _ => {}
        }
        config.is_some() || update.is_some()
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
        if let Some(panel) = self.ssh_host_keys.get(&pane) {
            let geo = panel.geometry(bounds, self.ui());
            let layer = Layer::new(Owner::Authentication, Some(panel.opened_at));
            layer.dialog(nodes, panel.title(), clipped(geo.frame, window), vec![panel.text_before(), panel.prompt.fingerprint.clone(), panel.text_after()]);
            for (i, (rect, button)) in geo.buttons.iter().zip(panel.buttons()).enumerate() {
                layer.add(nodes, Role::Button, Part::Item(i as u64), button.label(), clipped(*rect, window));
            }
            return Some(layer.id(Part::Item(panel.focus as u64)));
        }
        let panel = self.ssh_auth.get(&pane)?;
        let geo = panel.geometry(bounds, self.ui());
        let layer = Layer::new(Owner::Authentication, Some(panel.opened_at));
        let mut description = Vec::new();
        if self.prompt_dropped_text(Owner::Authentication) { description.push(t("Keys typed too early were ignored. Type again.").to_owned()); }
        if panel.pending {
            description.push(t("Waiting for the SSH server…").to_owned());
        } else {
            description.extend(panel.rows.iter().filter_map(|row| if let Row::Text(text) = row { Some(text.clone()) } else { None }));
        }
        let dialog = layer.dialog(nodes, t("SSH authentication"), clipped(geo.frame, window), description);
        let mut focus = dialog;
        for &(index, rect) in geo.entries.iter().filter(|_| !panel.pending) {
            let bounds = clipped(rect, window);
            match &panel.rows[index] {
                Row::Text(_) => {}
                Row::Link(url) => {
                    let node = layer.add(nodes, Role::Button, Part::Item(index as u64), url, bounds);
                    if panel.focus == Focus::Link(index) { focus = node.id; }
                }
                Row::Prompt(prompt) => {
                    let id = layer.id(Part::Item(index as u64));
                    let label = panel.label(*prompt);
                    nodes.push(if panel.challenge.prompts[*prompt].echo {
                        Node::edit(id, dialog, &label, bounds, &panel.display(*prompt), None)
                    } else {
                        Node::secret(id, dialog, &label, bounds, panel.typed(*prompt))
                    });
                    if panel.focus == Focus::Prompt(*prompt) { focus = id; }
                }
            }
        }
        if let Some(rect) = geo.remember {
            let node = layer.add(nodes, Role::CheckBox, REMEMBER, t("Remember password"), clipped(rect, window));
            node.control_mut().checked = Some(panel.remember);
            if panel.focus == Focus::Remember { focus = node.id; }
        }
        for (part, label, rect) in [(CONFIRM, t("Continue"), geo.submit), (LEAVE, t("Cancel"), geo.cancel)].into_iter().skip(usize::from(panel.pending)) {
            layer.add(nodes, Role::Button, part, label, clipped(rect, window)).focusable = false;
        }
        Some(focus)
    }

    fn accessible_vault_dialog(&self, nodes: &mut Vec<Node>, window: Rect, owner: Owner, (dialog, area, unlocked): (&VaultDialog, Rect, bool)) -> Option<NodeId> {
        let layout = crate::vault_settings::vault_layout(area, self.ui(), dialog, unlocked);
        let layer = Layer::new(owner, Some(dialog.opened_at));
        let entry = dialog.kind.entry().map(|entry| entry.label.clone());
        let status = self.vault_dialog_status(dialog).map(str::to_owned);
        let parent = layer.dialog(nodes, dialog.kind.title(), clipped(layout.frame, window), entry.into_iter().chain(status).collect());
        let mut focus = parent;
        let menu = dialog.menu(unlocked);
        for (i, &rect) in layout.rows.iter().enumerate().filter(|(_, rect)| rect.h > 0.0) {
            let bounds = clipped(rect, window);
            let part = Part::Item(i as u64);
            if let Some(label) = menu.get(i) {
                layer.add(nodes, Role::Button, part, t(label), bounds);
            } else if dialog.masked(i) {
                nodes.push(Node::secret(layer.id(part), parent, dialog.field_label(i), bounds, dialog.typed(i)));
            } else {
                nodes.push(Node::edit(layer.id(part), parent, dialog.field_label(i), bounds, &dialog.display(i), None));
            }
            if i == dialog.focus && !dialog.waiting { focus = layer.id(part); }
        }
        for (part, label, rect) in [(REVEAL, dialog.reveal_label(), layout.reveal), (LEAVE, Some(dialog.end_label()), layout.cancel), (CONFIRM, dialog.primary(), layout.primary)] {
            let Some(label) = label else { continue };
            let node = layer.add(nodes, Role::Button, part, label, clipped(rect, window));
            node.focusable = false;
            if dialog.waiting && node.id == layer.id(CONFIRM) { node.disable(); }
        }
        Some(focus)
    }

    fn accessible_switcher(&self, nodes: &mut Vec<Node>, window: Rect) -> Option<NodeId> {
        let (frame, rows) = self.mru_layout()?;
        let layer = Layer::new(Owner::Switcher, None);
        let name = t("Switch tabs in order of recent use");
        let mut focus = layer.dialog(nodes, name, clipped(frame, window), Vec::new());
        layer.list(nodes, name, clipped(frame, window));
        for (tab, rect, selected) in rows {
            let node = layer.add(nodes, Role::ListItem, Part::Item(self.tabs[tab].key), &self.tab_title(tab), clipped(rect, window));
            node.selected = selected;
            node.focusable = selected;
            node.invokable = false;
            if selected { focus = node.id; }
        }
        Some(focus)
    }

    fn accessible_menu(&self, nodes: &mut Vec<Node>, window: Rect) -> Option<NodeId> {
        let menu = self.menu.as_ref()?;
        let geo = self.menu_geometry()?;
        let layer = Layer::new(Owner::Menu, Some(menu.opened_at));
        let mut focus = layer.dialog(nodes, t("Context menu"), clipped(geo.frame, window), Vec::new());
        for (i, rect) in geo.rows {
            let node = layer.add(nodes, Role::MenuItem, Part::Item(i as u64), menu.entries[i].shown_label(), clipped(rect, window));
            if menu.selected == Some(i) { focus = node.id; }
            if !menu.enabled(i) { node.disable(); }
        }
        Some(focus)
    }

    fn accessible_close(&self, nodes: &mut Vec<Node>, window: Rect) -> Option<NodeId> {
        let confirm = self.close_confirm.as_ref()?;
        let geo = self.close_geometry()?;
        let layer = Layer::new(Owner::Close, Some(confirm.opened_at));
        let programs = confirm.programs.iter().take(geo.listed).cloned().chain(more(confirm.programs.len() - geo.listed)).collect();
        let mut focus = layer.dialog(nodes, self.close_heading(confirm), clipped(geo.frame, window), programs);
        for (i, rect) in geo.buttons.iter().enumerate().filter(|(i, _)| self.close_button_shown(*i)) {
            let id = layer.add(nodes, Role::Button, Part::Item(i as u64), confirm.button_label(i), clipped(*rect, window)).id;
            if self.close_button_chosen(confirm, i) { focus = id; }
        }
        Some(focus)
    }

    fn accessible_paste(&self, nodes: &mut Vec<Node>, window: Rect) -> Option<NodeId> {
        let confirm = self.paste_confirm.as_ref()?;
        let geo = self.paste_geometry()?;
        let layer = Layer::new(Owner::Paste, Some(confirm.opened_at));
        let details = geo.details.map(|_| confirm.size_details());
        let description = details.into_iter().chain(confirm.lines().take(geo.lines).map(str::to_owned)).chain(more(geo.remaining)).collect();
        let mut focus = layer.dialog(nodes, &confirm.title(), clipped(geo.frame, window), description);
        for (i, (rect, button)) in geo.buttons.iter().zip(confirm.buttons).enumerate() {
            let id = layer.add(nodes, Role::Button, Part::Item(i as u64), button.label(), clipped(*rect, window)).id;
            if confirm.button == i { focus = id; }
        }
        Some(focus)
    }

    fn accessible_overview(&self, nodes: &mut Vec<Node>, window: Rect) -> Option<NodeId> {
        let selected = self.overview?;
        let layer = Layer::new(Owner::Overview, None);
        let name = t("Pane overview");
        let mut focus = layer.dialog(nodes, name, window, Vec::new());
        layer.list(nodes, name, window);
        for card in self.overview_cards().1 {
            let node = layer.add(nodes, Role::ListItem, Part::Item(card.pane), &card.title, clipped(card.rect, window));
            node.selected = card.pane == selected;
            if node.selected { focus = node.id; }
        }
        Some(focus)
    }

    pub(super) fn activate_layer_node(&mut self, id: NodeId, action: &Action) {
        let owner = self.top_layer();
        self.sync_prompt_guard();
        if self.prompt_guarded(owner) { return; }
        if owner == Owner::Overlay { return self.activate_overlay_node(id, action); }
        if matches!(owner, Owner::Base | Owner::Authentication | Owner::Transfers) && self.activate_tab_node(id) { return; }
        if owner == Owner::Base && self.activate_notice_node(id, action) { return; }
        if owner == Owner::Choice || owner == Owner::Base && self.settings.is_some() { return self.activate_settings_node(id, action); }
        if owner == Owner::Base { return self.activate_terminal_node(id, action); }
        let mut nodes = Vec::new();
        self.accessible_layer(&mut nodes, Rect::new(0.0, 0.0, self.size.0, self.size.1));
        let Some(node) = nodes.into_iter().find(|node| node.id == id) else { return };
        match action {
            Action::Invoke(_) if node.invokable => self.invoke_layer_node(owner, &node),
            Action::Toggle(_) if node.control().checked.is_some() => self.press_accessible(node.bounds),
            Action::Focus(_) | Action::SelectItem(_) if node.focusable => self.focus_layer_node(owner, &node),
            _ => return,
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

    fn focus_layer_node(&mut self, owner: Owner, node: &Node) {
        if node.role == Role::Edit { return self.press_accessible(node.bounds); }
        let chosen = |opened, count| Layer::new(owner, Some(opened)).position(node.id, count);
        match owner {
            Owner::Menu => if let Some(menu) = &mut self.menu {
                menu.selected = chosen(menu.opened_at, menu.entries.len()).or(menu.selected);
            },
            Owner::Close => if let Some(confirm) = &mut self.close_confirm {
                confirm.button = chosen(confirm.opened_at, crate::close::BUTTONS.len()).unwrap_or(confirm.button);
            },
            Owner::Paste => if let Some(confirm) = &mut self.paste_confirm {
                confirm.button = chosen(confirm.opened_at, confirm.buttons.len()).unwrap_or(confirm.button);
            },
            Owner::Overview => {
                let layer = Layer::new(owner, None);
                let card = self.overview_cards().1.into_iter().find(|card| layer.id(Part::Item(card.pane)) == node.id);
                self.overview = card.map(|card| card.pane).or(self.overview);
            }
            Owner::Settings => if let Some(page) = &mut self.settings {
                let unlocked = page.vault.unlocked;
                if let Some(dialog) = page.vault_dialog.as_mut().filter(|dialog| !dialog.waiting) {
                    dialog.focus = chosen(dialog.opened_at, dialog.menu(unlocked).len()).unwrap_or(dialog.focus);
                }
            },
            Owner::Authentication => {
                let Some(pane) = self.focused_pane() else { return };
                if let Some(panel) = self.ssh_host_keys.get_mut(&pane) {
                    panel.focus = chosen(panel.opened_at, panel.buttons().len()).unwrap_or(panel.focus);
                } else if let Some(panel) = self.ssh_auth.get_mut(&pane) {
                    if node.role == Role::CheckBox {
                        panel.focus = Focus::Remember;
                    } else if let Some(row) = chosen(panel.opened_at, panel.rows.len()).filter(|&row| matches!(panel.rows[row], Row::Link(_))) {
                        panel.focus = Focus::Link(row);
                    }
                }
            }
            Owner::Base | Owner::Switcher | Owner::Vault | Owner::PasteEditor | Owner::Forward | Owner::Overlay | Owner::Quick | Owner::Transfers
                | Owner::ProfileChoice | Owner::Choice | Owner::Rewind => {}
        }
    }
}
