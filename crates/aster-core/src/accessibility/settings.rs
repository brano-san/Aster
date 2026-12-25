use super::{clipped, hashed, Action, Node, NodeId, Role, ROOT};
use crate::app::App;
use crate::i18n::t;
use crate::input::{Key, Mods};
use crate::profiles_page::{layout::row_action, TreeKind};
use crate::settings::{ConfigValues, Control, Row, RowKind, SettingsPage, PAGES, SETTINGS};
use crate::settings_colors::SchemeTab;
use aster_gfx::render::Rect;

#[derive(Clone, Copy, Hash)]
enum Part<'a> {
    Page,
    Search,
    Clear,
    PageMenu,
    Pages,
    Link(usize),
    Tabs,
    Tab(usize),
    ShowHidden,
    Scheme(usize),
    Restart,
    Rows,
    Section(&'a str),
    Row(&'a str),
    Name(&'a str),
    Button(&'a str, usize),
    Choices,
    Choice(&'a str, usize),
}

fn id(part: Part) -> NodeId { hashed(11, part) }

fn span(first: Rect, last: Rect) -> Rect { Rect::new(first.x, first.y, last.right() - first.x, last.bottom() - first.y) }

struct Surface<'a> {
    nodes: &'a mut Vec<Node>,
    window: Rect,
}

impl Surface<'_> {
    fn add(&mut self, parent: NodeId, part: Part, role: Role, name: &str, bounds: Rect) -> &mut Node {
        let mut node = Node::new(id(part), Some(parent), role, name, clipped(bounds, self.window));
        node.invokable = matches!(role, Role::Button | Role::ListItem | Role::Tab);
        node.focusable = node.invokable;
        self.nodes.push(node);
        self.nodes.last_mut().expect("added node")
    }

    fn tabs(&mut self, name: &str, tabs: [Rect; 2], labels: [&str; 2], selected: usize) {
        self.add(id(Part::Page), Part::Tabs, Role::TabList, name, span(tabs[0], tabs[1]));
        for (k, rect) in tabs.into_iter().enumerate() {
            self.add(id(Part::Tabs), Part::Tab(k), Role::Tab, labels[k], rect).selected = k == selected;
        }
    }
}

impl App {
    pub(super) fn accessible_settings(&self, nodes: &mut Vec<Node>, window: Rect) -> Option<NodeId> {
        let page = self.settings.as_ref()?;
        let geo = self.presented_settings()?;
        let mut surface = Surface { nodes, window };
        let root = id(Part::Page);
        surface.add(ROOT, Part::Page, Role::Dialog, t("Settings"), geo.page).focusable = true;
        let mut focus = root;
        if let Some(prompt) = page.search_prompt() {
            let mut node = Node::edit(id(Part::Search), root, prompt, clipped(geo.field, window), &page.query, self.accessible_positions(&page.query));
            node.control_mut().settable = true;
            if !self.settings_search_unfocused(page) { focus = node.id; }
            surface.nodes.push(node);
            if !page.query.is_empty() { surface.add(root, Part::Clear, Role::Button, t("Clear"), geo.clear).focusable = false; }
        }
        if let Some(rect) = geo.page_menu {
            surface.add(root, Part::PageMenu, Role::Button, page.page_title(), rect);
        }
        if let (Some(first), Some(last)) = (geo.pages.first(), geo.pages.last()) {
            surface.add(root, Part::Pages, Role::List, t("Settings"), span(*first, *last));
            for (k, rect) in geo.pages.iter().enumerate() {
                surface.add(id(Part::Pages), Part::Link(k), Role::ListItem, t(PAGES[k]), *rect).selected = !page.searching() && page.page == k;
            }
        }
        if let Some(tabs) = geo.profile_tabs {
            surface.tabs(t("Profiles"), tabs, [t("Profiles"), t("Advanced")], usize::from(page.profiles_advanced));
        }
        if let Some(rect) = geo.show_hidden {
            surface.add(root, Part::ShowHidden, Role::CheckBox, t("Show hidden"), rect).control_mut().checked = Some(page.show_hidden_profiles);
        }
        if let Some(bar) = geo.scheme_bar {
            surface.tabs(t("Color scheme"), bar.tabs, SchemeTab::ALL.map(SchemeTab::label), usize::from(page.scheme_tab == SchemeTab::Light));
            for (k, (_, rect, label)) in page.scheme_buttons(bar).into_iter().enumerate().filter(|(_, (visible, ..))| *visible) {
                surface.add(root, Part::Scheme(k), Role::Button, label, rect).focusable = false;
            }
        }
        if let Some(rect) = geo.restart {
            let node = surface.add(root, Part::Restart, Role::Button, t("Restart to apply"), rect);
            if page.focus_visible && page.selected == page.shown.len() { focus = node.id; }
        }
        surface.add(root, Part::Rows, if page.colors_page() { Role::List } else { Role::Group }, page.page_title(), geo.list);
        if page.extensions_page() || self.config_editor_layout().is_some() { return Some(focus); }
        surface.window = clipped(geo.list, window);
        let mut values = ConfigValues::new(&self.config);
        for row in &geo.rows {
            let shown = clipped(row.rect, surface.window);
            if shown.w <= 0.0 || shown.h <= 0.0 { continue; }
            match row.kind {
                RowKind::Section(name) => { surface.add(id(Part::Rows), Part::Section(name), Role::Label, t(name), row.rect); }
                RowKind::Item(n) => {
                    let target = self.accessible_setting_row(&mut surface, page, row, n, &mut values);
                    if n == page.selected && (page.focus_visible || page.editing_current() || page.capture.is_some() || page.choice_menu.is_some()) { focus = target; }
                }
            }
        }
        if let (Some((_, first)), Some((_, last))) = (geo.suggestions.first(), geo.suggestions.last()) {
            let key = page.current_item().map(|item| page.row_key(item)).unwrap_or_default();
            surface.window = window;
            surface.add(root, Part::Choices, Role::List, t("Results"), span(*first, *last));
            for &(index, rect) in &geo.suggestions {
                let (selected, label) = page.suggestion(index);
                let node = surface.add(id(Part::Choices), Part::Choice(&key, index), Role::ListItem, &label, rect);
                node.selected = selected;
                if selected && page.choice_menu.is_some() { focus = node.id; }
            }
        }
        Some(focus)
    }

    fn accessible_setting_row(&self, surface: &mut Surface, page: &SettingsPage, row: &Row, n: usize, values: &mut ConfigValues) -> NodeId {
        let item = page.shown[n];
        let key = page.row_key(item);
        let (rows, target) = (id(Part::Rows), id(Part::Row(&key)));
        let selected = n == page.selected;
        let mut add = |role, name: &str, description: String| {
            let node = surface.add(rows, Part::Row(&key), role, name, row.rect);
            node.focusable = true;
            node.describe(description);
        };
        if page.application_page() && n < crate::settings::APPLICATION_ACTIONS.len() {
            if n == 0 { add(Role::Button, self.application_update_label(), String::new()); }
            else { add(Role::Button, t(SETTINGS[item].label), t(SETTINGS[item].hint).to_owned()); }
        } else if let Some(action) = page.shortcut(item) {
            let layout = page.shortcut_rows.get(&item);
            let chips = layout.into_iter().flat_map(|layout| &layout.chips).map(|(lines, _)| lines.join(" ")).collect::<Vec<_>>().join(", ");
            let hint = layout.map(|layout| layout.hint_lines.join(" ")).unwrap_or_default();
            add(Role::Button, &action.label_for(page.shortcut_name(item)), [chips, hint].join("\n"));
        } else if let Some(sync) = page.sync_row(item) {
            let editing = selected && page.editing_current();
            let confirming = page.sync.confirming(sync);
            let (label, detail) = page.sync.labels(sync);
            add(Role::Group, &label, page.notice.clone().filter(|_| editing).unwrap_or(detail));
            let buttons = sync.buttons(confirming, editing);
            let rects = crate::sync_settings::button_rects(row.control, self.ui(), buttons.len(), editing);
            for (k, (button, rect)) in buttons.iter().zip(rects).enumerate() {
                let node = surface.add(target, Part::Button(&key, k), Role::Button, button.label(), rect);
                if !self.sync_button_enabled(*button) { node.disable(); }
            }
            if editing {
                let text = page.edit_text();
                let node = Node::edit(id(Part::Name(&key)), target, t("Config name"), clipped(row.control, surface.window), text, self.accessible_positions(text));
                surface.nodes.push(node);
                return id(Part::Name(&key));
            }
            if page.focus_visible { return id(Part::Button(&key, if confirming { 0 } else { page.sync.action.min(buttons.len() - 1) })); }
        } else if let Some(vault) = page.vault_at(item) {
            let (label, hint) = vault.labels(&page.vault);
            add(Role::Button, label, page.vault_notice().filter(|_| selected).unwrap_or(hint).to_owned());
        } else if let Some(scheme) = page.scheme_at(item) {
            let marked = page.scheme_item(if page.colors_page() { &page.effective_scheme } else { self.current_scheme() }) == Some(item);
            let source = scheme.source.as_deref().unwrap_or_else(|| if scheme.custom { t("Custom scheme") } else { t("Built-in") }).to_owned();
            if page.colors_page() {
                add(Role::ListItem, &scheme.name, source);
                surface.nodes.last_mut().expect("scheme row").selected = marked;
            } else {
                add(Role::Button, &scheme.name, if marked { format!("{source} · {}", t("Current")) } else { source });
            }
        } else if let Some(tree) = page.tree_at(item) {
            let role = if tree.kind == TreeKind::DefaultsHeader { Role::Label } else { Role::Button };
            let mut detail = page.notice.iter().filter(|_| selected).cloned().collect::<Vec<_>>();
            if let TreeKind::Profile(k) = tree.kind {
                let profile = &page.profiles[k];
                if detail.is_empty() { detail.push(profile.shown_detail().to_owned()); }
                detail.extend(profile.tags().into_iter().filter(|tag| tag.0).map(|tag| tag.1.to_owned()));
            }
            add(role, page.tree_label(&tree.kind), detail.join("\n"));
            if let TreeKind::Header(header) = &tree.kind {
                surface.nodes.last_mut().expect("tree row").control_mut().expanded = Some(page.searching() || !page.collapsed.contains(header));
            }
            if let Some(label) = self.tree_action_label(page, &tree.kind) {
                surface.add(target, Part::Button(&key, 0), Role::Button, label, row_action(row.rect, self.ui())).focusable = false;
            }
        } else {
            self.accessible_setting(surface, page, (row, n), &key, values);
        }
        target
    }

    fn accessible_setting(&self, surface: &mut Surface, page: &SettingsPage, (row, n): (&Row, usize), key: &str, values: &mut ConfigValues) {
        let setting = &SETTINGS[page.shown[n]];
        let selected = n == page.selected;
        let role = match setting.control {
            Control::Toggle => Role::CheckBox,
            Control::Run { .. } => Role::Button,
            Control::ReadOnly(_) => Role::Label,
            Control::Text | Control::Color | Control::StringList | Control::Table => Role::Edit,
            Control::Choice(_) | Control::Schemes | Control::Profiles | Control::Number { .. } | Control::Percent { .. } | Control::Font { .. } => Role::ComboBox,
        };
        let mut description = self.setting_detail(page, setting, selected).0.to_owned();
        let mut node = if matches!(role, Role::Edit | Role::ComboBox) {
            let editing = selected && page.editing_current();
            let text = if editing { page.edit_text().to_owned() } else { self.setting_text_from(setting, values) };
            let positions = if editing { self.accessible_positions(&text) } else { None };
            Node::edit(id(Part::Row(key)), id(Part::Rows), t(setting.label), clipped(row.rect, surface.window), &text, positions)
        } else {
            Node::new(id(Part::Row(key)), Some(id(Part::Rows)), role, t(setting.label), clipped(row.rect, surface.window))
        };
        node.role = role;
        node.focusable = true;
        node.invokable = role == Role::Button;
        match setting.control {
            Control::ReadOnly(_) => description = self.setting_text_from(setting, values),
            Control::Toggle => node.control_mut().checked = Some(values.displayed(setting.key).and_then(|value| value.as_bool()) == Some(true)),
            Control::Run { action, label } => description = [self.run_label(action, label), &description].join("\n"),
            control => {
                let control_state = node.control_mut();
                control_state.settable = control.editable();
                if role == Role::ComboBox { control_state.expanded = Some(selected && (page.choice_menu.is_some() || !page.font_matches.is_empty())); }
            }
        }
        node.describe(description);
        if !self.setting_enabled(setting) {
            node.disable();
            node.focusable = true;
        }
        surface.nodes.push(node);
    }

    pub(super) fn activate_settings_node(&mut self, target: NodeId, action: &Action) {
        let mut nodes = Vec::new();
        self.accessible_settings(&mut nodes, Rect::new(0.0, 0.0, self.size.0, self.size.1));
        let Some(node) = nodes.into_iter().find(|node| node.id == target && !node.control().disabled) else { return };
        self.dirty = true;
        if target == id(Part::Search) {
            self.press_setting(node.bounds);
            if let Action::SetValue(_, text) = action {
                if let Some(clear) = self.settings.as_ref().filter(|page| !page.query.is_empty()).and_then(|_| self.presented_settings()) { self.press_setting(clear.clear); }
                self.settings_text(text);
            }
            return;
        }
        let Some(page) = &self.settings else { return };
        let shown = page.shown.iter().map(|item| page.row_key(*item)).position(|key| id(Part::Row(&key)) == target);
        if let Some(n) = shown { return self.activate_setting_row(n, &node, action); }
        if node.parent == Some(id(Part::Choices)) { return self.activate_setting_choice(target, action); }
        if !matches!(action, Action::Focus(_)) && (node.invokable || node.control().checked.is_some()) {
            self.press_setting(node.bounds);
            if let Some(page) = self.settings.as_mut().filter(|page| page.shown.iter().any(|item| node.parent == Some(id(Part::Row(&page.row_key(*item)))))) {
                page.focus_visible = true;
            }
        }
    }

    fn press_setting(&mut self, bounds: Rect) {
        if bounds.w > 0.0 && bounds.h > 0.0 { self.settings_click(bounds.x + bounds.w / 2.0, bounds.y + bounds.h / 2.0); }
    }

    fn activate_setting_choice(&mut self, target: NodeId, action: &Action) {
        let Some(page) = &mut self.settings else { return };
        let key = page.current_item().map(|item| page.row_key(item)).unwrap_or_default();
        let count = page.choice_menu.as_ref().map_or(page.font_matches.len(), |menu| menu.len());
        let Some(index) = (0..count).find(|index| id(Part::Choice(&key, *index)) == target) else { return };
        match &mut page.choice_menu {
            Some(menu) => menu.index = index,
            None => page.font_index = index,
        }
        if !matches!(action, Action::Focus(_)) { self.settings_key(Key::Enter, Mods::NONE); }
    }

    fn activate_setting_row(&mut self, n: usize, node: &Node, action: &Action) {
        let expanded = node.control().expanded;
        let leaves_list = node.role == Role::ComboBox && matches!(action, Action::Expand(_, false));
        match action {
            Action::Expand(_, open) if expanded.is_none_or(|expanded| expanded == *open) => return,
            Action::Toggle(_) if node.control().checked.is_none() => return,
            Action::Invoke(_) if !node.invokable => return,
            Action::SetValue(..) if !node.control().settable => return,
            _ => {}
        }
        if leaves_list { return self.settings_key(Key::Escape, Mods::NONE); }
        if !self.focus_setting(n) { return; }
        match action {
            Action::SetValue(_, text) => self.write_setting(text),
            Action::Invoke(_) | Action::Toggle(_) | Action::Expand(..) => self.settings_key(Key::Enter, Mods::NONE),
            Action::SelectItem(_) if node.role == Role::ListItem => self.settings_key(Key::Enter, Mods::NONE),
            _ => {}
        }
    }
}

impl SettingsPage {
    fn suggestion(&self, index: usize) -> (bool, std::borrow::Cow<'_, str>) {
        match &self.choice_menu {
            Some(menu) => (menu.index == index, menu.label(index)),
            None => (self.font_index == index, self.font_matches[index].as_str().into()),
        }
    }
}
