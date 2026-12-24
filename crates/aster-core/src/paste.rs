use crate::app::{App, PaneTransfer, Effect, dropped_text};
use crate::i18n::{one_decimal, t, tf, tn};
use crate::input::Key;
use aster_gfx::render::Rect;
use std::time::{Instant, Duration};
use crate::keys::paste_bytes_with_controls;
use crate::panes::PaneId;
use aster_vt::{Scroll, TermMode};
use std::sync::Arc;

pub const PREVIEW_LINES: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PasteReason {
    Multiline,
    RunBlock(u64, String),
    Large,
    Controls,
    Clipboard,
    ClipboardRead,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PasteButton {
    Paste,
    Run,
    OneLine,
    Edit,
    Cancel,
    Allow,
    AllowPane,
    Deny,
}

impl PasteButton {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Paste => t("Paste"),
            Self::Run => t("Run"),
            Self::OneLine => t("Paste as one line"),
            Self::Edit => t("Edit…"),
            Self::Cancel => t("Cancel"),
            Self::Allow => t("Allow"),
            Self::AllowPane => t("Always for this pane"),
            Self::Deny => t("Deny"),
        }
    }

    fn width(self) -> f32 {
        match self {
            Self::OneLine | Self::AllowPane => 150.0,
            _ => 96.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PasteConfirm {
    pub(crate) opened_at: Instant,
    pub text: String,
    pub button: usize,
    pub(crate) reason: PasteReason,
    pub(crate) buttons: &'static [PasteButton],
    pub(crate) source: Option<(crate::panes::PaneId, String)>,
    pub(crate) read: Option<crate::input::PasteTarget>,
    targets: Vec<crate::paste_target::Recipient>,
    filter_controls: bool,
    line_count: usize,
    preview: Vec<String>,
}

impl PasteConfirm {
    pub fn lines(&self) -> impl Iterator<Item = &str> {
        self.preview.iter().map(String::as_str)
    }

    pub(crate) fn title(&self) -> String {
        match self.reason {
            PasteReason::RunBlock(_, ref title) => tf("Run this code in {pane}?", &[("pane", title)]),
            PasteReason::Multiline => tn("Paste {n} line?|Paste {n} lines?", self.line_count as u64),
            PasteReason::Large => t("Paste a large amount of text?").to_owned(),
            PasteReason::Controls => t("The text contains control characters").to_owned(),
            PasteReason::ClipboardRead => t("This program wants to read the clipboard").to_owned(),
            PasteReason::Clipboard => tf("{pane} wants to write to the clipboard", &[("pane", self.source.as_ref().map_or("", |(_, name)| name.as_str()))]),
        }
    }

    pub(crate) fn size_details(&self) -> String {
        if self.read.is_some() { return self.source.as_ref().map(|(_, name)| name.clone()).unwrap_or_default(); }
        let lines = tn("{n} line|{n} lines", self.line_count as u64);
        let bytes = self.text.len() as f64;
        let size = if bytes >= 1024.0 * 1024.0 {
            tf("{size} MB", &[("size", &one_decimal(bytes / (1024.0 * 1024.0)))])
        } else if bytes >= 1024.0 {
            tf("{size} KB", &[("size", &one_decimal(bytes / 1024.0))])
        } else {
            tn("{n} byte|{n} bytes", self.text.len() as u64)
        };
        tf("{lines}, {size}", &[("lines", &lines), ("size", &size)])
    }
}

fn visible_control(c: char) -> char {
    match c {
        '\t' => c,
        '\u{0}'..='\u{1f}' => char::from_u32(0x2400 + c as u32).unwrap_or('\u{fffd}'),
        '\u{7f}' => '\u{2421}',
        c if c.is_control() => '\u{fffd}',
        c => c,
    }
}

fn payload_lines(text: &str, trim: bool) -> impl Iterator<Item = &str> {
    let text = if trim { text.trim_end_matches(['\r', '\n', ' ', '\t']) } else { text };
    paste_lines(text).chain(text.ends_with(['\r', '\n']).then_some(""))
}

fn preview(text: &str, trim: bool) -> (Vec<String>, usize) {
    let mut lines = payload_lines(text, trim);
    let preview = lines.by_ref().take(PREVIEW_LINES).map(|line| {
        line.char_indices().nth(1024).map_or(line, |(end, _)| &line[..end]).chars().map(visible_control).collect()
    }).collect::<Vec<_>>();
    let line_count = (preview.len() + lines.count()).max(1);
    (preview, line_count)
}

fn paste_warning(text_len: usize, lines: usize, bracketed: bool, warn_multiline: bool, limit_kib: u32) -> Option<PasteReason> {
    if limit_kib != 0 && text_len as u64 > u64::from(limit_kib) * 1024 {
        Some(PasteReason::Large)
    } else if warn_multiline && !bracketed && lines > 1 {
        Some(PasteReason::Multiline)
    } else {
        None
    }
}

pub fn one_line(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    for line in paste_lines(text).map(str::trim).filter(|line| !line.is_empty()) {
        if !result.is_empty() { result.push(' '); }
        result.push_str(line);
    }
    result
}

fn paste_lines(mut rest: &str) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let Some(end) = rest.find(['\r', '\n']) else { return Some(std::mem::take(&mut rest)) };
        let (line, separator) = rest.split_at(end);
        rest = separator.strip_prefix("\r\n").unwrap_or(&separator[1..]);
        Some(line)
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct PasteGeometry {
    pub frame: Rect,
    pub title: Rect,
    pub details: Option<Rect>,
    pub preview: Rect,
    pub lines: usize,
    pub remaining: usize,
    pub buttons: Vec<Rect>,
}

pub fn geometry(content: Rect, s: f32, line_h: f32, confirm: &PasteConfirm) -> PasteGeometry {
    let w = (560.0 * s).min(content.w - 32.0 * s).max(220.0 * s).round();
    let pad = (16.0 * s).round();
    let title_h = (28.0 * s).round();
    let details_h = if confirm.reason != PasteReason::Multiline { (20.0 * s).round() } else { 0.0 };
    let button_h = (32.0 * s).round();
    let fixed_h = pad + title_h + details_h + (8.0 * s).round() + pad + button_h + pad;
    let room = ((content.h - 24.0 * s - fixed_h - 16.0 * s) / line_h).max(0.0) as usize;
    let rows = if confirm.read.is_some() { 0 } else { confirm.line_count.min(PREVIEW_LINES + 1).min(room) };
    let lines = if confirm.line_count > rows && rows > 1 { rows - 1 } else { rows.min(PREVIEW_LINES) };
    let remaining = if rows > lines { confirm.line_count - lines } else { 0 };
    let preview_h = if rows == 0 { 0.0 } else { (rows as f32 * line_h + 16.0 * s).round() };
    let h = fixed_h + preview_h;
    let x = (content.x + (content.w - w) / 2.0).round();
    let y = (content.y + ((content.h - h) / 3.0).max(12.0 * s)).round();
    let frame = Rect::new(x, y, w, h);
    let title = Rect::new(x + pad, y + pad, w - 2.0 * pad, title_h);
    let details = (details_h > 0.0).then(|| Rect::new(title.x, title.bottom(), title.w, details_h));
    let preview = Rect::new(x + pad, title.bottom() + details_h + (8.0 * s).round(), w - 2.0 * pad, preview_h);
    let gap = (8.0 * s).round();
    let total: f32 = confirm.buttons.iter().map(|b| b.width()).sum();
    let button_scale = s.min((title.w - gap * (confirm.buttons.len() - 1) as f32) / total);
    let by = preview.bottom() + pad;
    let mut right = frame.right() - pad;
    let mut buttons = vec![Rect::default(); confirm.buttons.len()];
    for (button, rect) in confirm.buttons.iter().zip(&mut buttons).rev() {
        let width = (button.width() * button_scale).floor();
        *rect = Rect::new(right - width, by, width, button_h);
        right -= width + gap;
    }
    PasteGeometry { frame, title, details, preview, lines, remaining, buttons }
}

impl App {
    pub fn image_paste_target(&self) -> Option<(crate::panes::PaneId, u64)> {
        if !self.config.clipboard.paste_images || !self.terminal_has_focus() || self.search.is_some()
            || self.ssh_auth_active() || self.offered_pane().is_some() { return None; }
        let pane = self.focused_pane()?;
        let p = self.panes.get(&pane)?;
        (!p.read_only && !p.profile.viewer && p.exited.is_none() && !p.disconnected && !p.files_only
            && (p.profile.ssh.is_none() || self.can_browse(pane))).then_some((pane, p.generation))
    }

    pub fn image_paste_failed(&mut self, error: &str) {
        self.toast(tf("Could not paste the image: {error}", &[("error", error)]), crate::app::TOAST);
    }

    pub fn image_paste_saved(&mut self, pane: crate::panes::PaneId, session: u64, local: std::path::PathBuf) {
        if self.input_blocked(pane) { return; }
        if !self.panes.get(&pane).is_some_and(|p| p.generation == session && p.exited.is_none()) { return; }
        if self.can_browse(pane) { self.upload_paste_image(pane, session, local); }
        else if self.panes[&pane].profile.ssh.is_some() { self.image_paste_failed(t("SSH file transfer is unavailable")); }
        else { self.insert_image_path(pane, session, &local.to_string_lossy()); }
    }

    pub(crate) fn insert_image_path(&mut self, pane: crate::panes::PaneId, session: u64, path: &str) {
        if self.input_blocked(pane) { return; }
        let Some(p) = self.panes.get(&pane).filter(|p| p.generation == session && p.exited.is_none() && !p.disconnected) else { return };
        let text = crate::app::dropped_text(&p.profile, &[path.to_owned()]);
        self.send_paste(pane, &text, 0, 0);
        self.toast(tf("Image saved to {path}", &[("path", path)]), crate::app::TOAST);
    }

    pub fn paste_confirm(&self) -> Option<&PasteConfirm> {
        self.paste_confirm.as_ref()
    }

    pub(crate) fn needs_paste_warning(&self, text: &str, bracketed: bool) -> Option<PasteReason> {
        if text.chars().any(crate::keys::paste_control) { return Some(PasteReason::Controls); }
        let terminal = &self.config.terminal;
        let lines = if terminal.warn_on_multiline_paste && !bracketed { payload_lines(text, terminal.trim_whitespace_on_paste).take(2).count() } else { 0 };
        paste_warning(text.len(), lines, bracketed, terminal.warn_on_multiline_paste, terminal.large_paste_warning_kib)
    }

    pub(crate) fn ask_paste_for(&mut self, text: String, reason: PasteReason, targets: Vec<crate::panes::PaneId>, filter_controls: bool) {
        use PasteButton::{Cancel, Edit, OneLine, Paste};
        let (preview, line_count) = preview(&text, self.config.terminal.trim_whitespace_on_paste);
        let buttons: &[_] = if line_count > 1 { &[Paste, OneLine, Edit, Cancel] } else { &[Paste, Edit, Cancel] };
        self.paste_confirm = Some(PasteConfirm { text, button: 0, opened_at: self.clock(), reason, buttons, source: None, read: None, targets: self.recipients(&targets), filter_controls, line_count, preview });
        self.guard_late_prompt(crate::pointer::Owner::Paste);
        self.dirty = true;
    }

    pub(crate) fn ask_block_run(&mut self, pane: crate::panes::PaneId, generation: u64, text: String) {
        let (preview, line_count) = preview(&text, true);
        let p = &self.panes[&pane];
        let title = self.redact_output(p.name.as_ref().or(p.title.as_ref()).unwrap_or(&p.profile.name).clone());
        self.paste_confirm = Some(PasteConfirm { text, opened_at: self.clock(), button: 0, reason: PasteReason::RunBlock(generation, title), buttons: &[PasteButton::Cancel, PasteButton::Run], targets: self.recipients(&[pane]), source: None, read: None, filter_controls: true, line_count, preview });
        self.dirty = true;
    }

    pub(crate) fn ask_clipboard_write(&mut self, pane: crate::panes::PaneId, name: String, text: String) {
        use PasteButton::{Allow, AllowPane, Deny};
        let (preview, line_count) = preview(&text, true);
        self.paste_confirm = Some(PasteConfirm { text, button: 0, opened_at: self.clock(), reason: PasteReason::Clipboard, buttons: &[Allow, AllowPane, Deny], source: Some((pane, name)), read: None, targets: Vec::new(), filter_controls: false, line_count, preview });
        self.dirty = true;
    }

    pub fn paste_geometry(&self) -> Option<PasteGeometry> {
        let line_h = self.metrics.map_or(17.0 * self.scale, |m| m.h);
        self.paste_confirm.as_ref().map(|c| geometry(self.chrome.content, self.ui(), line_h, c))
    }

    fn finish_paste(&mut self, button: PasteButton) {
        let Some(mut c) = self.paste_confirm.take() else { return };
        let targets = c.targets.into_iter().filter(|r| self.recipient(r.pane) == Some(*r)).map(|r| r.pane).collect::<Vec<_>>();
        if c.filter_controls { c.text = c.text.replace(crate::keys::paste_control, " "); }
        self.dirty = true;
        if let Some(target) = c.read {
            self.decide_program_read(target, button);
            self.show_next_clipboard_write();
            return;
        }
        match button {
            PasteButton::Run => {
                if let PasteReason::RunBlock(generation, _) = c.reason {
                    let mut batch = crate::paste_stream::Batch::new(&c.text, 0, 0);
                    for pane in targets {
                        if self.block_target_ready(pane, generation) && self.focus_block_target(pane) {
                            batch.send(self, pane);
                            self.write(pane, vec![b'\r']);
                        }
                    }
                }
            }
            PasteButton::Paste | PasteButton::OneLine => {
                let text = if button == PasteButton::OneLine { one_line(&c.text) } else { c.text };
                let mut batch = crate::paste_stream::Batch::new(&text, 0, 0);
                for pane in targets { batch.send(self, pane); }
            }
            PasteButton::Edit => self.edit_paste(c.text, targets, false),
            PasteButton::Cancel | PasteButton::Deny => {}
            PasteButton::Allow | PasteButton::AllowPane => {
                if let Some((pane, _)) = c.source {
                    self.allow_clipboard_write(pane, c.text, button == PasteButton::AllowPane);
                }
            }
        }
        self.show_next_clipboard_write();
    }

    pub(crate) fn paste_key(&mut self, key: Key) {
        let Some(c) = self.paste_confirm.as_mut() else { return };
        self.dirty = true;
        match key {
            Key::Escape => {
                let button = if c.reason == PasteReason::Clipboard { PasteButton::Deny } else { PasteButton::Cancel };
                self.finish_paste(button);
            }
            Key::Enter | Key::Space => {
                let b = c.buttons[c.button];
                self.finish_paste(b);
            }
            Key::Left | Key::Up => c.button = (c.button + c.buttons.len() - 1) % c.buttons.len(),
            Key::Right | Key::Down | Key::Tab => c.button = (c.button + 1) % c.buttons.len(),
            _ => {}
        }
    }

    pub(crate) fn paste_click(&mut self, x: f32, y: f32) {
        let Some(geo) = self.paste_geometry() else { return };
        let Some(confirm) = &self.paste_confirm else { return };
        if let Some(i) = geo.buttons.iter().position(|b| b.contains(x, y)) {
            let button = confirm.buttons[i];
            self.finish_paste(button);
        } else if !geo.frame.contains(x, y) {
            self.finish_paste(if confirm.reason == PasteReason::Clipboard { PasteButton::Deny } else { PasteButton::Cancel });
        }
    }

    pub fn paste_vault(&mut self, input: u64, text: String) {
        if self.vault_prompt.is_some() {
            if input == self.vault_input_id {
                self.vault_prompt_text(&text);
            }
            return;
        }
        if self.ssh_auth_pasted(input, &text) { return; }
        if input == self.vault_input_id && self.settings.as_ref().is_some_and(|p| p.editing_passphrase() || p.editor.as_ref().is_some_and(|e| e.password_focused())) {
            self.settings_text(&text);
        }
    }

    pub fn paste_path(&mut self, path: &str) {
        if path.is_empty() || path.chars().any(char::is_control) || self.offered_pane().is_some() {
            return;
        }
        if self.focused_pane().and_then(|pane| self.panes.get(&pane)).is_none_or(|pane| pane.exited.is_some()) {
            self.open_default_tab();
            self.track_tab();
        }
        if let Some((id, pane)) = self.focused_pane().and_then(|id| self.panes.get(&id).map(|pane| (id, pane))) {
            let text = dropped_text(&pane.profile, &[path.to_owned()]);
            let bytes = paste_bytes_with_controls(&text, self.paste_mode(), false, self.config.terminal.paste_raw_controls);
            self.write(id, bytes);
        }
    }

    pub(crate) fn normalize_paste(&self, text: String) -> String {
        if self.config.terminal.paste_newlines_as_spaces && text.contains(['\r', '\n']) {
            text.replace("\r\n", " ").replace(['\r', '\n'], " ")
        } else { text }
    }

    pub fn startup_paste_ready(&self) -> bool {
        self.overlay.is_none() && !self.ssh_auth_active() && self.focused_pane().is_some_and(|id| {
            self.panes.get(&id).is_some_and(|p| p.accepts_text() && !p.read_only && p.exited.is_none()) && self.mux_source(id) != Some(id)
        })
    }

    pub fn paste(&mut self, text: String) {
        if text.is_empty() || self.layer_paste(self.pointer_owner(), &text) || self.config_editor_text(&text) { return; }
        let text = self.normalize_paste(text);
        if self.primary.editing() && self.replace_field_selection(&text.replace(['\r', '\n'], " ")) { return; }
        if let Some(o) = self.overlay.as_mut() {
            o.insert(&text.replace(['\r', '\n'], " "));
            self.dirty = true;
            self.session_search_edited();
            return;
        }
        if self.rename.is_some() {
            return self.rename_text(&text.replace(['\r', '\n'], " "));
        }
        if self.pane_rename.is_some() {
            return self.pane_rename_text(&text.replace(['\r', '\n'], " "));
        }
        if self.files.is_some() {
            return self.files_text(&text.replace(['\r', '\n'], " "));
        }
        if self.settings.is_some() {
            return self.settings_text(&text.replace(['\r', '\n'], " "));
        }
        if self.sidebar_focused() {
            return self.sidebar_text(&text.replace(['\r', '\n'], " "));
        }
        if self.rearranging() {
            return;
        }
        if self.ssh_auth_active() { return; }
        if let Some(pane) = self.offered_pane() {
            if let Some((PaneTransfer::AwaitingFiles | PaneTransfer::DebugPath { .. }, p)) = self.offers.get_mut(&pane) {
                p.push_str(text.lines().next().unwrap_or_default());
            }
            self.dirty = true;
            return;
        }
        if self.search_paste(&text) {
            return;
        }
        self.paste_terminal(text);
    }

    pub(crate) fn paste_terminal(&mut self, text: String) {
        if self.tabs.is_empty() { return; }
        if !self.broadcasting() && self.focused_pane().is_some_and(|id| self.input_blocked(id)) { return; }
        let targets: Vec<_> = self.paste_targets().into_iter().filter_map(|id| {
            if self.input_blocked(id) { return None; }
            self.pane_paste_mode(id).map(|mode| (id, mode))
        }).collect();
        if targets.is_empty() { return; }
        let bracketed = targets.iter().all(|(_, mode)| mode.contains(TermMode::BRACKETED_PASTE));
        if let Some(reason) = self.needs_paste_warning(&text, bracketed) {
            return self.ask_paste_for(text, reason, targets.into_iter().map(|(id, _)| id).collect(), false);
        }
        if targets.len() == 1 && text.len() <= crate::paste_stream::THRESHOLD {
            let (pane, mode) = targets[0];
            if self.panes.get(&pane).is_some_and(|p| !p.files_only) {
                let terminal = &self.config.terminal;
                self.write(pane, crate::keys::paste_bytes_with_controls(&text, mode, terminal.trim_whitespace_on_paste, terminal.paste_raw_controls));
            }
            return;
        }
        let mut batch = crate::paste_stream::Batch::new(&text, 0, 0);
        for (pane, mode) in targets { batch.send_with_mode(self, pane, mode); }
    }

    pub(crate) fn paste_mode(&self) -> TermMode {
        let mut mode = self.mode();
        if !self.config.terminal.bracketed_paste {
            mode.remove(TermMode::BRACKETED_PASTE);
        }
        mode
    }

    pub(crate) fn paste_targets(&self) -> Vec<PaneId> {
        if self.broadcasting() { self.broadcast_targets() } else { self.focused_pane().into_iter().collect() }
    }

    pub(crate) fn pane_paste_mode(&self, pane: PaneId) -> Option<TermMode> {
        if self.mux_source(pane) == Some(pane) { return None; }
        let mut mode = self.panes.get(&pane).filter(|p| !p.files_only)?.terminal.lock().mode();
        if !self.config.terminal.bracketed_paste { mode.remove(TermMode::BRACKETED_PASTE); }
        Some(mode)
    }

    pub(crate) fn send_paste(&mut self, pane: PaneId, text: &str, chars: usize, delay_ms: u32) {
        crate::paste_stream::Batch::new(text, chars, delay_ms).send(self, pane);
    }

    pub(crate) fn stream_paste_payload(&mut self, pane: PaneId, payload: String, bracketed: bool, chars: usize, delay_ms: u32) {
        self.stream_shared_paste(pane, Arc::new(payload), bracketed, chars, delay_ms);
    }

    pub(crate) fn stream_shared_paste(&mut self, pane: PaneId, payload: Arc<String>, bracketed: bool, chars: usize, delay_ms: u32) {
        if self.input_blocked(pane) { return; }
        let Some(p) = self.panes.get(&pane) else { return };
        if !p.accepts_text() || p.exited.is_some() { return; }
        if self.config.terminal.scroll_on_input { p.terminal.lock().scroll(Scroll::Bottom); }
        self.note_input(pane, payload.as_bytes());
        let (job, progress) = crate::paste_stream::PasteJob::new(payload, bracketed, chars, Duration::from_millis(delay_ms.into()));
        let p = self.panes.get_mut(&pane).unwrap();
        p.paste_progress.push_back(progress);
        let effect = Effect::StreamPaste { pane, origin: pane, job };
        if p.pending.is_some() {
            if !p.queued.is_empty() { p.queued_inputs.push(Effect::Write { pane, origin: Some(pane), bytes: std::mem::take(&mut p.queued) }); }
            p.queued_inputs.push(effect);
        } else { self.effects.push(effect); }
        self.dirty = true;
        self.reset_blink();
        self.schedule_timer();
    }
}

#[cfg(test)]
#[path = "../test/paste.rs"]
mod tests;
