use crate::app::{App, Effect};
use crate::i18n::t;
use crate::input::{Key, Mods};
use crate::keymap::{Action, Chord, Outcome};
use crate::settings::{CONFIG_FILE, PAGES};
use aster_gfx::render::Rect;
use std::time::Instant;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ConfigStatus {
    #[default]
    Unchecked,
    Valid,
    Saving,
    Missing,
    Unreadable(String),
    Unsaved(String),
}

pub(crate) const MISSING: &str = "A new file with the current settings is created the next time you change a setting.";

impl ConfigStatus {
    pub fn error(&self) -> Option<&str> {
        match self {
            Self::Unreadable(error) | Self::Unsaved(error) => Some(error),
            Self::Unchecked | Self::Valid | Self::Saving | Self::Missing => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Button {
    Retry,
    Discard,
    Open,
    Dismiss,
}

impl Button {
    pub fn label(self) -> &'static str {
        match self {
            Self::Retry => t("Retry"),
            Self::Discard => t("Discard change, use the file on disk"),
            Self::Open => t("Open the config file"),
            Self::Dismiss => t("Dismiss"),
        }
    }
}

pub(crate) const LINES: usize = 4;

pub(crate) struct Notice {
    status: ConfigStatus,
    dismissed: bool,
    closing: bool,
    pub focus: Option<usize>,
    pub opened_at: Instant,
    pub lines: Vec<String>,
    pub widths: Vec<f32>,
}

pub(crate) struct Geometry {
    pub frame: Rect,
    pub title: Rect,
    pub text: Rect,
    pub line_h: f32,
    pub buttons: Vec<Rect>,
}

impl Notice {
    pub fn title(&self) -> &'static str {
        match self.status {
            ConfigStatus::Unsaved(_) => t("Settings were not saved"),
            ConfigStatus::Missing => t("The config file is missing"),
            _ => t("The config file could not be read"),
        }
    }

    pub fn buttons(&self) -> &'static [Button] {
        if matches!(self.status, ConfigStatus::Unsaved(_)) { &[Button::Retry, Button::Discard, Button::Open, Button::Dismiss] } else { &[Button::Open, Button::Dismiss] }
    }

    pub fn text(&self) -> String {
        if self.status == ConfigStatus::Missing { return t(MISSING).to_owned(); }
        let error = self.status.error().unwrap_or_default();
        if matches!(self.status, ConfigStatus::Unsaved(_)) {
            if !self.closing { return error.to_owned(); }
            return format!("{}\n{error}", t("Retry saving or discard your changes before closing."));
        }
        format!("{error}\n{}", t("Changes to settings are not saved until the file is fixed."))
    }
}

impl App {
    pub(crate) fn saving_settings(&self) -> bool {
        self.config_editor.saving() || self.config_status == ConfigStatus::Saving
            || self.effects.iter().any(|e| matches!(e, Effect::SaveConfig(_) | Effect::SaveSchemeChange { .. } | Effect::SaveRawConfig { .. }))
    }

    pub fn settings_block_exit(&self) -> bool {
        self.saving_settings() || self.config_editor.save_failed() || matches!(self.config_status, ConfigStatus::Unsaved(_))
    }

    pub fn confirm_settings_saved(&mut self) -> bool {
        if !self.settings_block_exit() { return true; }
        if matches!(self.config_status, ConfigStatus::Unsaved(_)) {
            self.set_config_status(self.config_status.clone());
            if let Some(notice) = &mut self.config_notice {
                notice.dismissed = false;
                notice.closing = true;
            }
            self.focus_config_notice(0);
        } else if self.config_editor.save_failed() && !self.config_editor.saving() {
            if let Some(page) = PAGES.iter().position(|page| *page == CONFIG_FILE) { self.open_settings_page(page); }
            self.toast(t("Retry saving or discard your changes before closing.").into(), crate::app::TOAST);
        } else {
            self.toast(t("Saving configuration…").into(), crate::app::TOAST);
        }
        false
    }

    pub fn set_config_status(&mut self, status: ConfigStatus) {
        if status.error().is_some() || status == ConfigStatus::Missing {
            let refused_again = self.config_status == ConfigStatus::Saving && matches!(status, ConfigStatus::Unsaved(_));
            if self.config_notice.as_ref().is_none_or(|notice| notice.status != status || refused_again && notice.dismissed) {
                self.config_notice = Some(Notice { status: status.clone(), dismissed: false, closing: false, focus: None, opened_at: self.clock(), lines: Vec::new(), widths: Vec::new() });
            }
        } else if status != ConfigStatus::Saving {
            self.config_notice = None;
        }
        self.config_status = status;
        self.dirty = true;
    }

    fn config_page_open(&self) -> bool {
        self.settings.as_ref().is_some_and(|page| !page.searching() && PAGES.get(page.page) == Some(&CONFIG_FILE))
    }

    pub(crate) fn acknowledge_config_notice(&mut self) {
        let open = self.config_page_open();
        if let Some(notice) = self.config_notice.as_mut() { notice.dismissed |= open && notice.focus.is_none(); }
    }

    pub(crate) fn shown_config_notice(&self) -> Option<&Notice> {
        self.config_notice.as_ref().filter(|notice| !notice.dismissed && !self.startup_locked())
    }

    pub(crate) fn config_notice_geometry(&self) -> Option<Geometry> {
        let notice = self.shown_config_notice()?;
        let s = self.ui();
        let content = self.chrome.content;
        let bottom = self.update_geometry().map_or(content.bottom(), |update| update.frame.y);
        let margin = (16.0 * s).round();
        let pad = (14.0 * s).round();
        let gap = (8.0 * s).round();
        let line_h = (18.0 * s).round();
        let button_h = (30.0 * s).round();
        let w = notice_width(content, s);
        let title_h = (22.0 * s).round();
        let text_h = notice.lines.len().clamp(1, LINES) as f32 * line_h;
        let inner = w - 2.0 * pad;
        let mut rows: Vec<Vec<f32>> = Vec::new();
        for width in notice.widths.iter().map(|width| width.min(inner)) {
            match rows.last_mut() {
                Some(row) if row.iter().map(|placed| placed + gap).sum::<f32>() + width <= inner => row.push(width),
                _ => rows.push(vec![width]),
            }
        }
        let buttons_h = (rows.len().max(1) as f32 * (button_h + gap)) - gap;
        let h = 2.0 * pad + title_h + text_h + (12.0 * s).round() + buttons_h;
        let x = (content.right() - w - margin).max(content.x).round();
        let y = (bottom - h - margin).max(content.y + gap).round();
        let title = Rect::new(x + pad, y + pad, inner, title_h);
        let text = Rect::new(title.x, title.bottom(), title.w, text_h);
        let mut top = y + h - pad - buttons_h;
        let mut buttons = Vec::with_capacity(notice.widths.len());
        for row in rows {
            let mut left = x + w - pad + gap - row.iter().map(|width| width + gap).sum::<f32>();
            for width in row {
                buttons.push(Rect::new(left, top, width, button_h));
                left += width + gap;
            }
            top += button_h + gap;
        }
        Some(Geometry { frame: Rect::new(x, y, w, h), title, text, line_h, buttons })
    }

    pub(crate) fn config_notice_click(&mut self, x: f32, y: f32) -> bool {
        let Some(geo) = self.config_notice_geometry() else { return false };
        if !geo.frame.contains(x, y) {
            if let Some(notice) = self.config_notice.as_mut() { self.dirty |= notice.focus.take().is_some(); }
            return false;
        }
        if let Some(i) = geo.buttons.iter().position(|r| r.contains(x, y)) { self.press_config_notice(i); }
        self.dirty = true;
        true
    }

    pub(crate) fn press_config_notice(&mut self, index: usize) {
        let Some(notice) = self.config_notice.as_mut() else { return };
        let Some(&button) = notice.buttons().get(index) else { return };
        notice.dismissed = true;
        notice.focus = None;
        self.dirty = true;
        match button {
            Button::Dismiss => {}
            Button::Open => if let Some(page) = PAGES.iter().position(|page| *page == CONFIG_FILE) { self.run(Action::SettingsTab(page)); },
            Button::Retry | Button::Discard => {
                self.config_notice = None;
                self.push(if button == Button::Retry { Effect::RetrySettings } else { Effect::DiscardSettings });
            }
        }
    }

    pub(crate) fn focus_config_notice(&mut self, button: usize) {
        if self.shown_config_notice().is_none() { return; }
        if let Some(update) = self.update_notice.as_mut() { update.focus = None; }
        if let Some(notice) = self.config_notice.as_mut() { notice.focus = Some(button); }
        self.dirty = true;
    }

    pub(crate) fn config_notice_focus(&self) -> Option<usize> {
        self.shown_config_notice().and_then(|notice| notice.focus)
    }

    pub(crate) fn notice_focused(&self) -> bool {
        self.update_focused() || self.config_notice_focus().is_some()
    }

    pub(crate) fn config_notice_key(&mut self, key: Key, mods: Mods) -> bool {
        let Some(focus) = self.config_notice_focus() else { return false };
        let Some(notice) = self.config_notice.as_mut() else { return false };
        self.dirty = true;
        if mods.ctrl || mods.alt || mods.meta || self.keymap.is_pending() {
            self.swallow_chord = Some(key);
            if let Outcome::Action(action) = self.keymap.press(Chord { key, mods }) {
                notice.focus = None;
                self.run_shortcut(action, mods);
            }
            return true;
        }
        let count = notice.buttons().len();
        match key {
            Key::Escape => { notice.dismissed = true; notice.focus = None; }
            Key::Left | Key::Up => notice.focus = Some(focus.saturating_sub(1)),
            Key::Right | Key::Down => notice.focus = Some((focus + 1).min(count - 1)),
            Key::Tab => notice.focus = Some((focus + if mods.shift { count - 1 } else { 1 }) % count),
            Key::Enter | Key::Space => self.press_config_notice(focus),
            _ => {}
        }
        self.swallow_char = key == Key::Space;
        true
    }
}

pub(crate) fn notice_width(content: Rect, s: f32) -> f32 {
    (440.0 * s).min(content.w - 2.0 * (16.0 * s).round()).max(240.0 * s).round()
}

#[cfg(test)]
#[path = "../test/config_notice.rs"]
mod tests;
