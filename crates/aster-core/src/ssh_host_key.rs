use crate::app::{App, Effect};
use crate::i18n::{t, tf};
use crate::input::{Key, Mods, MouseButton};
use crate::panes::PaneId;
use aster_gfx::render::Rect;
use aster_proto::ssh::{HostKeyAnswer, HostKeyDecision, HostKeyPrompt};
use std::cell::{Cell, RefCell};
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Button {
    Copy,
    Once,
    Trust,
    Replace,
    Cancel,
}

impl Button {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Copy => t("Copy fingerprint"),
            Self::Once => t("Connect once"),
            Self::Trust => t("Trust and connect"),
            Self::Replace => t("Replace and connect"),
            Self::Cancel => t("Cancel"),
        }
    }

    fn decision(self) -> Option<HostKeyDecision> {
        match self {
            Self::Once => Some(HostKeyDecision::Once),
            Self::Trust | Self::Replace => Some(HostKeyDecision::Trust),
            Self::Cancel => Some(HostKeyDecision::Cancel),
            Self::Copy => None,
        }
    }
}

const ASK: &[Button] = &[Button::Copy, Button::Once, Button::Trust, Button::Cancel];
const CHANGED: &[Button] = &[Button::Copy, Button::Once, Button::Replace, Button::Cancel];

pub(crate) struct Panel {
    pub prompt: HostKeyPrompt,
    pub opened_at: Instant,
    pub focus: usize,
    pub rows: Cell<(usize, usize)>,
    pub button_widths: RefCell<Vec<f32>>,
}

pub(crate) struct Geometry {
    pub frame: Rect,
    pub title: Rect,
    pub body: Rect,
    pub fingerprint: Rect,
    pub after: Rect,
    pub buttons: Vec<Rect>,
}

impl Panel {
    fn new(prompt: HostKeyPrompt, opened_at: Instant) -> Self {
        let focus = if prompt.changed_line.is_some() || prompt.other_key.is_some() { CHANGED.len() - 1 } else { 1 };
        Self { prompt, opened_at, focus, rows: Cell::new((2, 2)), button_widths: RefCell::new(Vec::new()) }
    }

    pub(crate) fn changed(&self) -> bool {
        self.prompt.changed_line.is_some()
    }

    pub(crate) fn buttons(&self) -> &'static [Button] {
        if self.changed() { CHANGED } else { ASK }
    }

    pub(crate) fn title(&self) -> &'static str {
        if self.changed() { t("Host key changed") } else { t("Unknown host key") }
    }

    pub(crate) fn text_before(&self) -> String {
        let host = &self.prompt.host;
        let lead = if self.changed() {
            tf("The host key of {host} has changed. Someone could be intercepting the connection, or the key was replaced.", &[("host", host)])
        } else if let Some(stored) = &self.prompt.other_key {
            tf("{host} already has a {stored} key in the list of known hosts, but the server offered a {algorithm} key. The server may have a new key, or someone could be intercepting the connection. Check the fingerprint with the server's administrator.",
                &[("host", host), ("stored", &stored.algorithm), ("algorithm", &self.prompt.algorithm)])
        } else {
            tf("{host} is not in the list of known hosts yet. Check the fingerprint with the server's administrator.", &[("host", host)])
        };
        format!("{lead}\n{}", tf("{algorithm} key fingerprint:", &[("algorithm", &self.prompt.algorithm)]))
    }

    pub(crate) fn text_after(&self) -> String {
        if let Some(stored) = &self.prompt.other_key {
            return tf("The stored key is on line {line} of {path}. Trust and connect adds the new key and keeps the stored one. Connect once keeps it for this connection only.", &[("line", &stored.line.to_string()), ("path", &self.prompt.known_hosts)]);
        }
        match self.prompt.changed_line {
            Some(line) => tf("The stored key is on line {line} of {path}. Replace and connect writes the new key in its place. Connect once leaves the file as it is.", &[("line", &line.to_string()), ("path", &self.prompt.known_hosts)]),
            None => tf("Trust and connect adds the key to {path}. Connect once keeps it for this connection only.", &[("path", &self.prompt.known_hosts)]),
        }
    }

    pub(crate) fn geometry(&self, pane: Rect, s: f32) -> Geometry {
        let pad = 14.0 * s;
        let line = 18.0 * s;
        let width = (pane.w - 2.0 * pad).clamp(0.0, 680.0 * s);
        let (before, after) = self.rows.get();
        let (before, after) = (before.max(1) as f32, after as f32);
        let height = (pad * 2.0 + 26.0 * s + before * line + 34.0 * s + after * line + 14.0 * s + 30.0 * s).min(pane.h);
        let frame = Rect::new(pane.x + (pane.w - width) / 2.0, pane.y + (pane.h - height) / 3.0, width, height).snap();
        let inner = frame.inset(pad, pad);
        let title = Rect::new(inner.x, inner.y, inner.w, 24.0 * s);
        let body = Rect::new(inner.x, title.bottom() + 2.0 * s, inner.w, before * line);
        let fingerprint = Rect::new(inner.x, body.bottom() + 4.0 * s, inner.w, 26.0 * s);
        let after = Rect::new(inner.x, fingerprint.bottom() + 4.0 * s, inner.w, after * line);
        let y = inner.bottom() - 30.0 * s;
        let gap = 6.0 * s;
        let buttons = self.buttons();
        let measured = self.button_widths.borrow();
        let widths: Vec<f32> = buttons.iter().enumerate().map(|(i, b)| measured.get(i).copied().unwrap_or(if *b == Button::Cancel { 110.0 } else { 160.0 } * s)).collect();
        let total: f32 = widths.iter().sum::<f32>() + gap * (buttons.len() - 1) as f32;
        let scale = (inner.w / total).min(1.0);
        let mut right = inner.right();
        let mut rects = vec![Rect::default(); buttons.len()];
        for (index, width) in widths.iter().enumerate().skip(1).rev() {
            let w = (width * scale).floor();
            rects[index] = Rect::new(right - w, y, w, 30.0 * s);
            right -= w + gap * scale;
        }
        rects[0] = Rect::new(inner.x, y, (widths[0] * scale).floor(), 30.0 * s);
        Geometry { frame, title, body, fingerprint, after, buttons: rects }
    }
}

impl App {
    pub(crate) fn show_ssh_host_key(&mut self, pane: PaneId, prompt: HostKeyPrompt) {
        let now = self.clock();
        self.ssh_host_keys.insert(pane, Panel::new(prompt, now));
        self.guard_ssh_prompt(pane);
        self.dirty = true;
    }

    pub(crate) fn finish_ssh_host_key_prompt(&mut self, pane: PaneId) {
        self.ssh_host_keys.remove(&pane);
    }

    pub(crate) fn press_ssh_host_key(&mut self, pane: PaneId, button: Button) {
        let Some(panel) = self.ssh_host_keys.get(&pane) else { return };
        self.dirty = true;
        if button == Button::Copy {
            let fingerprint = panel.prompt.fingerprint.clone();
            self.push(Effect::SetClipboard(self.redact_output(fingerprint)));
            return;
        }
        let id = panel.prompt.id;
        self.ssh_host_keys.remove(&pane);
        if let Some(decision) = button.decision() {
            self.push(Effect::SshHostKey { pane, answer: HostKeyAnswer { id, decision } });
        }
    }

    pub(crate) fn ssh_host_key_key(&mut self, key: Key, mods: Mods) -> bool {
        let Some(pane) = self.focused_pane().filter(|pane| self.ssh_host_keys.contains_key(pane)) else { return false };
        let Some(panel) = self.ssh_host_keys.get_mut(&pane) else { return false };
        let buttons = panel.buttons();
        self.dirty = true;
        match key {
            Key::Escape => self.press_ssh_host_key(pane, Button::Cancel),
            Key::Enter | Key::Space => {
                let button = buttons[panel.focus.min(buttons.len() - 1)];
                self.press_ssh_host_key(pane, button);
            }
            Key::Tab if mods.shift => panel.focus = (panel.focus + buttons.len() - 1) % buttons.len(),
            Key::Left | Key::Up => panel.focus = (panel.focus + buttons.len() - 1) % buttons.len(),
            Key::Tab | Key::Right | Key::Down => panel.focus = (panel.focus + 1) % buttons.len(),
            Key::Char('C') if mods.ctrl => self.press_ssh_host_key(pane, Button::Copy),
            _ => {}
        }
        true
    }

    pub(crate) fn ssh_host_key_click(&mut self, pane: PaneId, bounds: Rect, x: f32, y: f32, button: MouseButton) -> Option<bool> {
        let panel = self.ssh_host_keys.get(&pane)?;
        if button != MouseButton::Left {
            return Some(true);
        }
        let geo = panel.geometry(bounds, self.ui());
        let pressed = geo.buttons.iter().position(|rect| rect.contains(x, y)).map(|index| panel.buttons()[index]);
        if let Some(pressed) = pressed {
            self.press_ssh_host_key(pane, pressed);
        }
        self.dirty = true;
        Some(true)
    }
}

#[cfg(test)]
#[path = "../test/ssh_host_key.rs"]
mod tests;
