use crate::app::{App, Effect, TOAST};
use crate::i18n::t;
use crate::overlay::{OverlayKind, Pick};
use aster_gfx::render::Rect;
use std::path::PathBuf;

#[derive(Default)]
pub(crate) struct Notice {
    pub report: Option<PathBuf>,
    offer: bool,
}

pub(crate) fn buttons() -> [(&'static str, &'static str); 3] {
    [(t("Open report"), "open"), (t("Copy report"), "copy"), (t("Dismiss"), "dismiss")]
}

impl App {
    pub fn crash_notice(&mut self, report: Option<PathBuf>, offer: bool) {
        self.crash = Notice { report, offer };
        self.offer_crash_recovery();
        self.dirty = true;
    }

    pub(crate) fn offer_crash_recovery(&mut self) {
        if self.crash.offer && self.claim_prompt() {
            self.crash.offer = false;
            self.open_overlay(OverlayKind::CrashRecovery);
            self.guard_prompt(crate::pointer::Owner::Overlay);
        }
    }

    pub(crate) fn crash_picks(&self, recovery: bool) -> Vec<Pick> {
        let row = |(label, value): (&str, &str)| Pick { label: label.to_owned(), value: value.to_owned(), ..Pick::default() };
        if recovery { [(t("Yes"), "yes"), (t("No"), "no")].into_iter().map(row).collect() }
        else { buttons().into_iter().map(row).collect() }
    }

    pub(crate) fn choose_crash_action(&mut self, value: &str) {
        match value {
            "yes" | "no" => { self.overlay = None; self.push(Effect::CrashSafeMode(value == "yes")); }
            "dismiss" => { self.overlay = None; self.crash.report = None; }
            "open" | "copy" => {
                self.overlay = None;
                let Some(report) = self.crash.report.clone() else { return };
                if value == "open" { self.request_file_view(report); } else { self.push(Effect::CopyCrashReport(report)); }
            }
            _ => {}
        }
        self.dirty = true;
    }

    pub fn crash_clipboard(&mut self, result: Result<String, String>) {
        match result {
            Ok(text) => self.push(Effect::SetClipboard(self.redact_output(text))),
            Err(error) => self.toast(error, TOAST),
        }
    }

    pub(crate) fn crash_geometry(&self) -> Option<(Rect, [Rect; 3])> {
        self.crash.report.as_ref()?;
        if self.settings.is_some() || self.vault_prompt.is_some() || self.overlay.is_some() || self.menu.is_some() || self.close_confirm.is_some() || self.paste_confirm.is_some() { return None; }
        let content = self.chrome.content;
        let s = self.ui();
        let w = (418.0 * s).min((content.w - 16.0 * s).max(0.0));
        let frame = Rect::new(content.right() - w - 8.0 * s, content.y + 8.0 * s, w, 75.0 * s);
        let width = ((w - 24.0 * s) / 3.0).max(0.0);
        let rects = std::array::from_fn(|i| Rect::new(frame.x + 8.0 * s + i as f32 * (width + 4.0 * s), frame.y + 38.0 * s, width, 27.0 * s));
        Some((frame, rects))
    }
}

#[cfg(test)]
#[path = "../test/crash_notice.rs"]
mod tests;
