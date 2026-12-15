use crate::app::{App, Drag, SETTINGS_PANE, TOAST};
use crate::i18n::{t, tf};
use crate::input::{Key, Mods, MouseButton};
use crate::keymap::Action;
use crate::overlay::{OverlayKind, Pick};
use crate::profile_sidebar::{Focus, Geometry};
use aster_gfx::render::Rect;

pub(crate) struct Panel {
    pub query: String,
    pub names: Vec<String>,
    pub selected: usize,
    pub scroll: usize,
    pub focus: Focus,
    pub width: f32,
}

impl App {
    pub(crate) fn toggle_snippet_panel(&mut self) {
        if self.snippet_panel.take().is_none() {
            self.blur_sidebar();
            self.snippet_panel = Some(Panel { query: String::new(), names: Vec::new(), selected: 0, scroll: 0,
                focus: Focus::Filter, width: crate::profile_sidebar::DEFAULT_WIDTH });
            self.refresh_snippets();
        }
        self.dirty = true;
    }

    pub(crate) fn refresh_snippets(&mut self) {
        let Some(panel) = &mut self.snippet_panel else { return };
        self.list_motion.snippets = Default::default();
        let query = panel.query.to_lowercase();
        panel.names = self.config.snippets.iter().filter(|(name, snippet)| !name.trim().is_empty() &&
            (name.to_lowercase().contains(&query) || snippet.text.to_lowercase().contains(&query) || snippet.tags.iter().any(|tag| tag.to_lowercase().contains(&query))))
            .map(|(name, _)| name.clone()).collect();
        panel.selected = panel.selected.min(panel.names.len().saturating_sub(1));
        panel.scroll = panel.scroll.min(panel.selected);
    }

    pub(crate) fn place_snippets(&self, chrome: &mut crate::tabs::Chrome) {
        let Some(panel) = &self.snippet_panel else { return };
        if self.files.is_some() || self.focused_pane() == Some(SETTINGS_PANE) { return; }
        let rect = chrome.content;
        let w = (panel.width * self.ui()).round().min((rect.w * 0.5).floor());
        if w < self.ui() * 76.0 || rect.h < self.ui() * 54.0 { return; }
        chrome.snippets = Rect::new(rect.right() - w, rect.y, w, rect.h);
        chrome.content.w -= w;
    }

    pub(crate) fn snippet_geometry(&self) -> Option<Geometry> {
        let rect = self.chrome.snippets;
        if self.snippet_panel.is_none() || rect.w <= 0.0 { return None; }
        let mut geo = self.sidebar_geometry_at(rect);
        geo.grip.x = rect.x;
        Some(geo)
    }

    pub(crate) fn snippet_focused(&self) -> bool {
        self.snippet_panel.as_ref().is_some_and(|p| p.focus != Focus::None) && self.chrome.snippets.w > 0.0
    }

    pub(crate) fn snippet_filter_text(&mut self, text: &str) {
        if let Some(p) = &mut self.snippet_panel {
            p.focus = Focus::Filter;
            p.query.extend(text.chars().filter(|c| !c.is_control()));
            p.selected = 0;
            p.scroll = 0;
        }
        self.refresh_snippets();
        self.dirty = true;
    }

    pub(crate) fn snippet_key(&mut self, key: Key, mods: Mods) -> bool {
        let Some(geo) = self.snippet_geometry() else { return false };
        let p = self.snippet_panel.as_mut().unwrap();
        if p.focus == Focus::None { return false; }
        let page = geo.visible().max(1);
        let last = p.names.len().saturating_sub(1);
        match key {
            Key::Escape => p.focus = Focus::None,
            Key::Tab if !mods.ctrl => p.focus = if p.focus == Focus::Filter { Focus::Tree } else { Focus::None },
            Key::Up => p.selected = p.selected.saturating_sub(1),
            Key::Down => p.selected = (p.selected + 1).min(last),
            Key::PageUp => p.selected = p.selected.saturating_sub(page),
            Key::PageDown => p.selected = (p.selected + page).min(last),
            Key::Home => p.selected = 0,
            Key::End => p.selected = last,
            Key::Backspace => {
                if mods.ctrl { p.query.clear(); } else { p.query.pop(); }
                p.selected = 0;
                self.refresh_snippets();
                self.dirty = true;
                return true;
            }
            Key::Enter => {
                if let Some(name) = p.names.get(p.selected).cloned() { self.paste_snippet(&name, mods.shift); }
                return true;
            }
            Key::Delete if p.focus == Focus::Tree => {
                if let Some(name) = p.names.get(p.selected).cloned() { self.snippet_menu_action(name, Action::CloseTab); }
                return true;
            }
            Key::Char('V') if mods.ctrl => { self.request_paste(); return true; }
            _ => return false,
        }
        p.scroll = p.scroll.min(p.selected).max((p.selected + 1).saturating_sub(page));
        self.dirty = true;
        true
    }

    pub(crate) fn snippet_down(&mut self, x: f32, y: f32, button: MouseButton) -> bool {
        let Some(geo) = self.snippet_geometry().filter(|g| g.rect.contains(x, y)) else { return false };
        self.profile_sidebar.focus = Focus::None;
        let p = self.snippet_panel.as_mut().unwrap();
        if geo.grip.contains(x, y) && button == MouseButton::Left { self.drag = Drag::SnippetResize; return true; }
        if geo.filter.contains(x, y) { p.focus = Focus::Filter; return true; }
        let Some(row) = geo.hit_row(x, y, p.scroll as f32) else { return true };
        let Some(name) = p.names.get(row).cloned() else { return true };
        p.focus = Focus::Tree;
        p.selected = row;
        match button {
            MouseButton::Left => self.paste_snippet(&name, self.mouse_mods.shift),
            MouseButton::Right => self.open_snippet_menu(name, x, y),
            _ => {}
        }
        true
    }

    pub(crate) fn snippet_menu_action(&mut self, name: String, action: Action) {
        if self.config.read_only() { return self.warn_read_only_config(); }
        let Some(snippet) = self.config.snippets.get(&name) else { return };
        if action == Action::Settings {
            let text = snippet.text.clone();
            self.edit_snippet(name, text);
            return;
        }
        let rename = action == Action::RenameTab;
        self.open_overlay(if rename { OverlayKind::RenameSnippet } else { OverlayKind::DeleteSnippet });
        if let Some(o) = &mut self.overlay {
            if rename { o.set_query(&name); } else {
                o.question = Some(tf("Delete snippet {name}?", &[("name", &name)]));
                o.replace_results([("No", t("No")), ("Yes", t("Yes"))].map(|(value, label)| Pick { value: value.into(), label: label.into(), ..Pick::default() }).into());
            }
            o.snippet_text = Some(name);
        }
    }

    pub(crate) fn submit_snippet_change(&mut self, kind: OverlayKind, value: &str) {
        if self.config.read_only() { return self.warn_read_only_config(); }
        let Some(name) = self.overlay.as_ref().and_then(|o| o.snippet_text.clone()) else { return };
        let value = value.trim();
        if kind == OverlayKind::RenameSnippet && value != name && self.config.snippets.contains_key(value) {
            self.toast(t("A snippet with that name already exists").into(), TOAST);
            return;
        }
        self.overlay = None;
        self.dirty = true;
        if (kind == OverlayKind::DeleteSnippet && value != "Yes") || (kind == OverlayKind::RenameSnippet && (value.is_empty() || value == name || value.chars().any(char::is_control))) { return; }
        let mut config = self.config.clone();
        let Some(snippet) = config.snippets.remove(&name) else { return };
        if kind == OverlayKind::RenameSnippet { config.snippets.insert(value.into(), snippet); }
        self.set_config(config);
        self.push_save_config();
    }

    pub(crate) fn save_snippet_text(&mut self, name: &str, text: &str) {
        if self.config.read_only() { return self.warn_read_only_config(); }
        let mut config = self.config.clone();
        let Some(snippet) = config.snippets.get_mut(name) else { return };
        snippet.text = text.into();
        self.set_config(config);
        self.push_save_config();
    }
}

#[cfg(test)]
#[path = "../test/snippet_panel.rs"]
mod tests;
