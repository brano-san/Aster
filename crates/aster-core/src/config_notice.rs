use crate::app::App;
use crate::i18n::t;
use crate::keymap::Action;
use crate::settings::{CONFIG_FILE, PAGES};
use aster_gfx::render::Rect;
use std::time::Instant;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ConfigStatus {
    #[default]
    Unchecked,
    Valid,
    Saving,
    Unreadable(String),
    Unsaved(String),
}

impl ConfigStatus {
    pub fn error(&self) -> Option<&str> {
        match self {
            Self::Unreadable(error) | Self::Unsaved(error) => Some(error),
            Self::Unchecked | Self::Valid | Self::Saving => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Button {
    Open,
    Dismiss,
}

impl Button {
    pub fn label(self) -> &'static str {
        match self {
            Self::Open => t("Open the config file"),
            Self::Dismiss => t("Dismiss"),
        }
    }
}

pub(crate) const BUTTONS: [Button; 2] = [Button::Open, Button::Dismiss];
pub(crate) const LINES: usize = 4;

pub(crate) struct Notice {
    status: ConfigStatus,
    dismissed: bool,
    pub opened_at: Instant,
    pub lines: Vec<String>,
    pub widths: [f32; 2],
}

pub(crate) struct Geometry {
    pub frame: Rect,
    pub title: Rect,
    pub text: Rect,
    pub line_h: f32,
    pub buttons: [Rect; 2],
}

impl Notice {
    pub fn title(&self) -> &'static str {
        if matches!(self.status, ConfigStatus::Unsaved(_)) { t("Settings were not saved") } else { t("The config file could not be read") }
    }

    pub fn text(&self) -> String {
        let error = self.status.error().unwrap_or_default();
        if matches!(self.status, ConfigStatus::Unsaved(_)) { return error.to_owned(); }
        format!("{error}\n{}", t("Changes to settings are not saved until the file is fixed."))
    }
}

impl App {
    pub fn set_config_status(&mut self, status: ConfigStatus) {
        if status.error().is_some() {
            if self.config_notice.as_ref().is_none_or(|notice| notice.status != status) {
                self.config_notice = Some(Notice { status: status.clone(), dismissed: false, opened_at: self.clock(), lines: Vec::new(), widths: [0.0; 2] });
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
        if let Some(notice) = self.config_notice.as_mut() { notice.dismissed |= open; }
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
        let h = 2.0 * pad + title_h + text_h + (12.0 * s).round() + button_h;
        let x = (content.right() - w - margin).max(content.x).round();
        let y = (bottom - h - margin).max(content.y + gap).round();
        let title = Rect::new(x + pad, y + pad, w - 2.0 * pad, title_h);
        let text = Rect::new(title.x, title.bottom(), title.w, text_h);
        let top = y + h - pad - button_h;
        let [open, dismiss] = notice.widths;
        let right = x + w - pad;
        let buttons = [Rect::new(right - dismiss - gap - open, top, open, button_h), Rect::new(right - dismiss, top, dismiss, button_h)];
        Some(Geometry { frame: Rect::new(x, y, w, h), title, text, line_h, buttons })
    }

    pub(crate) fn config_notice_click(&mut self, x: f32, y: f32) -> bool {
        let Some(geo) = self.config_notice_geometry().filter(|geo| geo.frame.contains(x, y)) else { return false };
        if let Some(i) = geo.buttons.iter().position(|r| r.contains(x, y)) {
            if let Some(notice) = self.config_notice.as_mut() { notice.dismissed = true; }
            if BUTTONS[i] == Button::Open {
                if let Some(page) = PAGES.iter().position(|page| *page == CONFIG_FILE) { self.run(Action::SettingsTab(page)); }
            }
        }
        self.dirty = true;
        true
    }
}

pub(crate) fn notice_width(content: Rect, s: f32) -> f32 {
    (440.0 * s).min(content.w - 2.0 * (16.0 * s).round()).max(240.0 * s).round()
}

#[cfg(test)]
#[path = "../test/config_notice.rs"]
mod tests;
