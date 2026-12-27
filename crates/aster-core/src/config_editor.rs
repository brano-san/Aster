use crate::app::{App, Effect};
use crate::config::Config;
use crate::i18n::{t, tf};
use crate::input::{Key, Mods};
use crate::text_editor::TextEditor;
use aster_gfx::render::Rect;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Side {
    Current,
    Defaults,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Button {
    Save,
    Defaults,
    Reveal,
    Open,
    Reload,
}

const SHOWN_KEYS: usize = 5;

#[derive(Clone, Debug, Default)]
enum Validation {
    #[default]
    Valid,
    Unknown(String),
    Syntax { line: usize, message: String },
    Invalid(String),
}

#[derive(Default)]
pub(crate) struct ConfigEditor {
    pub file: TextEditor,
    pub defaults: Option<TextEditor>,
    pub focus: Option<Side>,
    pub selected: Option<Button>,
    pub cell_width: f32,
    pub path_rows: usize,
    ready: bool,
    available: bool,
    base: Option<String>,
    normalized_base: Option<String>,
    revision: u64,
    due: Option<std::time::Instant>,
    checking: Option<(u64, std::sync::mpsc::Receiver<Validation>)>,
    latest: Option<String>,
    deferred: bool,
    modified: bool,
    validation: Validation,
    saving: bool,
    save_failed: bool,
    pub(crate) dragging: bool,
    feedback: Option<String>,
    paste_sequence: u64,
    pending_paste: Option<u64>,
}

impl ConfigEditor {
    pub fn cancel_paste(&mut self) {
        self.pending_paste = None;
    }

    fn reset(&mut self, preserve_undo: bool) {
        let text = self.latest.as_deref().unwrap_or_default();
        if preserve_undo {
            self.file.key(Key::Char('A'), Mods { ctrl: true, ..Mods::NONE }, 1, true);
            self.file.insert(text);
            self.file.place_cursor(0, 0, false);
            self.file.top = 0;
            self.file.left = 0;
        } else {
            self.file = TextEditor::new(text);
        }
        self.base.clone_from(&self.latest);
        self.normalize_base();
        self.changed();
    }

    pub(crate) fn load_deferred(&mut self) {
        if std::mem::take(&mut self.deferred) { self.reset(false); }
    }

    fn receive(&mut self, source: Option<String>) {
        self.deferred = false;
        let reset = !self.ready || (!self.modified && self.base != source);
        self.ready = true;
        self.available = true;
        self.latest = source;
        if reset {
            self.cancel_paste();
            self.reset(false);
        }
    }

    fn normalize_base(&mut self) {
        self.normalized_base = self.base.as_deref().filter(|s| s.contains("\r\n")).map(|s| s.replace("\r\n", "\n"));
    }

    fn edit(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.feedback = None;
        self.modified = self.file.text() != self.normalized_base.as_ref().or(self.base.as_ref()).map_or("", String::as_str);
        self.save_failed &= self.modified;
    }

    fn changed(&mut self) {
        self.edit();
        self.due = None;
        self.validation = Self::validate(self.file.text());
    }

    fn defer(&mut self, now: std::time::Instant) {
        self.edit();
        self.due = Some(now + std::time::Duration::from_millis(150));
    }

    fn pending(&self) -> bool {
        self.due.is_some() || self.checking.as_ref().is_some_and(|(revision, _)| *revision == self.revision)
    }

    pub(crate) fn deadline(&self) -> Option<std::time::Instant> {
        self.due.filter(|_| self.checking.is_none())
    }

    pub(crate) fn poll(&mut self, now: std::time::Instant, wake: &crate::app::Wake) -> bool {
        if let Some((revision, result)) = &self.checking {
            let checked = match result.try_recv() {
                Ok(value) => Some(value),
                Err(std::sync::mpsc::TryRecvError::Empty) => return false,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => None,
            };
            let current = *revision == self.revision;
            self.checking = None;
            if current {
                self.validation = checked.unwrap_or_else(|| Self::validate(self.file.text()));
                return true;
            }
        }
        if self.due.take_if(|due| *due <= now).is_none() { return false; }
        let text = self.file.text().to_owned();
        let wake = wake.clone();
        let (send, receive) = std::sync::mpsc::sync_channel(1);
        if std::thread::Builder::new().name("aster-config-check".into()).spawn(move || {
            if send.send(Self::validate(&text)).is_ok() { wake(); }
        }).is_err() {
            self.validation = Self::validate(self.file.text());
            return true;
        }
        self.checking = Some((self.revision, receive));
        false
    }

    fn validate(text: &str) -> Validation {
        match toml::from_str::<toml::Value>(text) {
            Err(e) => {
                let prefix = e.span().and_then(|span| text.get(..span.start)).unwrap_or_default();
                let line = prefix.bytes().filter(|&b| b == b'\n').count() + 1;
                let column = prefix.rsplit('\n').next().unwrap_or_default().chars().count() + 1;
                let message = tf("Line {line}, column {column}: {error}", &[("line", &line.to_string()), ("column", &column.to_string()), ("error", e.message())]);
                Validation::Syntax { line, message }
            }
            Ok(value) => match Config::from_value(text, value) {
                Ok(config) if config.read_only() => Validation::Invalid(config.read_only_message()),
                Ok(_) => {
                    let keys = crate::unknown_keys::find(text);
                    if keys.is_empty() { return Validation::Valid; }
                    let more = keys.len().saturating_sub(SHOWN_KEYS);
                    let mut names = keys.into_iter().take(SHOWN_KEYS).collect::<Vec<_>>().join(", ");
                    if more > 0 { names = format!("{names} {}", tf("and {count} more", &[("count", &more.to_string())])); }
                    Validation::Unknown(tf("Unknown keys are kept but do nothing: {keys}", &[("keys", &names)]))
                }
                Err(error) => Validation::Invalid(error),
            },
        }
    }

    fn conflict(&self) -> bool {
        self.ready && self.available && self.base != self.latest
    }

    pub(crate) fn saving(&self) -> bool { self.saving }

    pub(crate) fn save_failed(&self) -> bool { self.save_failed }

    fn can_reload(&self) -> bool { !self.saving && (self.conflict() || self.save_failed) }

    fn writable(&self, read_only: bool) -> bool {
        self.available && !read_only && !self.saving
    }

    pub fn can_save(&self, read_only: bool) -> bool {
        self.writable(read_only) && self.modified && !self.conflict() && !self.pending() && matches!(self.validation, Validation::Valid | Validation::Unknown(_))
    }

    pub fn save_label(&self) -> &str {
        if self.pending() { return t("Checking configuration…"); }
        match (&self.validation, self.saving) {
            (_, true) => t("Saving configuration…"),
            (Validation::Syntax { .. }, _) => t("Syntax error"),
            (Validation::Invalid(_), _) => t("Invalid configuration"),
            _ => t("Save and apply"),
        }
    }

    pub fn status(&self, config: &Config) -> (String, bool) {
        if config.read_only() { return (config.read_only_message(), true); }
        if let Some(feedback) = &self.feedback { return (feedback.clone(), true); }
        if !self.available { return (t("The config file could not be read").into(), true); }
        if self.conflict() { return (t("The config file changed on disk").into(), true); }
        if self.pending() { return (t("Checking configuration…").into(), false); }
        match &self.validation {
            Validation::Syntax { message, .. } | Validation::Invalid(message) | Validation::Unknown(message) => (message.clone(), true),
            Validation::Valid => (t("The configuration is valid").into(), false),
        }
    }

    pub fn error_line(&self) -> Option<usize> {
        if self.pending() { return None; }
        match &self.validation {
            Validation::Syntax { line, .. } => Some(*line - 1),
            _ => None,
        }
    }

    fn editor_mut(&mut self, side: Side) -> &mut TextEditor {
        match side {
            Side::Current => &mut self.file,
            Side::Defaults => self.defaults.as_mut().expect("visible defaults"),
        }
    }

    fn toggle_defaults(&mut self) {
        if self.defaults.take().is_none() {
            self.defaults = Some(TextEditor::new(&Config::defaults_text()));
        } else if self.focus == Some(Side::Defaults) {
            self.focus = Some(Side::Current);
        }
        self.dragging = false;
    }
}

#[derive(Clone, Copy)]
pub(crate) struct EditorView {
    pub frame: Rect,
    pub title: Rect,
    pub text: Rect,
    pub row_height: f32,
    pub cell_width: f32,
}

impl EditorView {
    pub(crate) fn new(frame: Rect, s: f32, cell_width: f32) -> Self {
        let title = Rect::new(frame.x + 10.0 * s, frame.y, (frame.w - 20.0 * s).max(0.0), 28.0 * s);
        let gutter = (50.0 * s).min(frame.w * 0.25);
        let text = Rect::new(frame.x + gutter, title.bottom(), (frame.w - gutter - 6.0 * s).max(0.0), (frame.bottom() - title.bottom() - 5.0 * s).max(0.0));
        Self { frame, title, text, row_height: (20.0 * s).round().max(1.0), cell_width }
    }

    pub fn rows(self) -> usize { (self.text.h / self.row_height).floor().max(1.0) as usize }
    pub fn cols(self) -> usize { (self.text.w / self.cell_width).floor().max(1.0) as usize }

    pub(crate) fn position(self, x: f32, y: f32, editor: &TextEditor) -> (usize, usize) {
        let row = ((y - self.text.y) / self.row_height).floor().clamp(0.0, self.rows().saturating_sub(1) as f32) as usize;
        let col = ((x - self.text.x) / self.cell_width).round().clamp(0.0, self.cols() as f32) as usize;
        (editor.top + row, if x < self.text.x { 0 } else { editor.left + col })
    }
}

#[derive(Clone, Copy)]
pub(crate) struct ConfigLayout {
    pub path: Rect,
    pub save: Rect,
    pub defaults: Rect,
    pub reveal: Rect,
    pub open: Rect,
    pub reload: Option<Rect>,
    pub status: Rect,
    pub file: EditorView,
    pub reference: Option<EditorView>,
}

impl ConfigLayout {
    fn new(area: Rect, scale: f32, editor: &ConfigEditor) -> Self {
        let s = scale;
        let gap = 8.0 * s;
        let path = Rect::new(area.x, area.y, area.w, (6.0 + editor.path_rows.clamp(1, 3) as f32 * 16.0) * s);
        let count = 4 + usize::from(editor.can_reload());
        let per_row: usize = if area.w >= 680.0 * s { 4 } else { 2 };
        let width = ((area.w - (per_row - 1) as f32 * gap) / per_row as f32).max(0.0);
        let button = |i: usize| Rect::new(
            area.x + (i % per_row) as f32 * (width + gap),
            path.bottom() + (i / per_row) as f32 * (30.0 * s + gap),
            width, 30.0 * s,
        );
        let status = Rect::new(area.x, button(count - 1).bottom() + 3.0 * s, area.w, 38.0 * s);
        let work = Rect::new(area.x, status.bottom(), area.w, (area.bottom() - status.bottom()).max(0.0));
        let (file, reference) = if editor.defaults.is_none() {
            (work, None)
        } else if work.w >= 520.0 * s {
            let w = ((work.w - gap) / 2.0).max(0.0);
            (Rect::new(work.x, work.y, w, work.h), Some(Rect::new(work.x + w + gap, work.y, w, work.h)))
        } else {
            let h = ((work.h - gap) / 2.0).max(0.0);
            (Rect::new(work.x, work.y, work.w, h), Some(Rect::new(work.x, work.y + h + gap, work.w, h)))
        };
        let cell = if editor.cell_width > 0.0 { editor.cell_width } else { 8.0 * s };
        Self {
            path, save: button(0), defaults: button(1), reveal: button(2), open: button(3),
            reload: (count > 4).then(|| button(4)), status, file: EditorView::new(file, s, cell),
            reference: reference.map(|r| EditorView::new(r, s, cell)),
        }
    }

    fn view(self, side: Side) -> Option<EditorView> {
        match side { Side::Current => Some(self.file), Side::Defaults => self.reference }
    }

    fn hit(self, x: f32, y: f32) -> Option<Side> {
        if y >= self.file.text.y && self.file.frame.contains(x, y) { return Some(Side::Current); }
        self.reference.filter(|view| y >= view.text.y && view.frame.contains(x, y)).map(|_| Side::Defaults)
    }
}

impl App {
    pub fn set_config_editor_source(&mut self, source: Result<Option<String>, ()>) {
        match source {
            Ok(source) if self.settings.is_none() && !self.config_editor.modified && !self.config_editor.saving => {
                let editor = &mut self.config_editor;
                editor.cancel_paste();
                editor.deferred = !editor.ready || editor.base != source;
                editor.ready = true;
                editor.available = true;
                editor.latest = source;
            }
            Ok(source) => self.config_editor.receive(source),
            Err(()) => {
                self.config_editor.ready = true;
                self.config_editor.available = false;
            }
        }
        self.dirty = true;
    }

    pub fn config_editor_saved(&mut self, text: String) {
        let editor = &mut self.config_editor;
        editor.saving = false;
        editor.base = Some(text.clone());
        editor.normalize_base();
        editor.receive(Some(text));
        editor.changed();
        self.dirty = true;
    }

    pub fn config_editor_failed(&mut self, error: String) {
        self.config_editor.saving = false;
        self.config_editor.save_failed = self.config_editor.modified;
        self.config_editor.feedback = Some(error);
        self.dirty = true;
    }

    pub(crate) fn config_editor_layout(&self) -> Option<ConfigLayout> {
        let page = self.settings.as_ref()?;
        if !self.config_editor.ready || page.searching() || crate::settings::PAGES.get(page.page) != Some(&crate::settings::CONFIG_FILE) { return None; }
        Some(ConfigLayout::new(self.settings_geometry()?.list, self.ui(), &self.config_editor))
    }

    pub(crate) fn config_editor_focused(&self) -> bool {
        self.config_editor.focus.is_some() && self.config_editor_layout().is_some()
    }

    fn save_raw_config(&mut self) {
        let editor = &mut self.config_editor;
        if editor.pending() { editor.changed(); self.dirty = true; }
        if !editor.can_save(self.config.read_only()) { return; }
        editor.saving = true;
        let text = if editor.base.as_deref().is_some_and(|source| source.contains("\r\n")) {
            editor.file.text().replace('\n', "\r\n")
        } else {
            editor.file.text().to_owned()
        };
        self.effects.push(Effect::SaveRawConfig { text, expected: editor.base.clone() });
        self.dirty = true;
    }

    pub(crate) fn config_editor_text(&mut self, text: &str) -> bool {
        if self.overlay.is_some() || !self.config_editor_focused() { return false; }
        if let Some(layout) = self.config_editor_layout() {
            let now = self.clock();
            let editor = &mut self.config_editor;
            if editor.focus == Some(Side::Current) && editor.writable(self.config.read_only()) {
                if editor.file.insert(text) {
                    if text.chars().nth(1).is_none() { editor.defer(now); } else { editor.changed(); }
                }
                editor.file.reveal_cursor(layout.file.rows(), layout.file.cols());
                self.dirty = true;
            }
        }
        true
    }

    pub fn paste_config_editor(&mut self, request: u64, text: &str) {
        if self.config_editor.pending_paste == Some(request) {
            self.config_editor.cancel_paste();
            self.config_editor_text(text);
        }
    }

    pub(crate) fn config_editor_key(&mut self, key: Key, mods: Mods) -> bool {
        let Some(layout) = self.config_editor_layout() else { return false };
        self.config_editor.cancel_paste();
        if mods.ctrl && matches!(key, Key::PageUp | Key::PageDown) { return false; }
        if key == Key::Escape {
            return self.config_editor.focus.take().is_some() | self.config_editor.selected.take().is_some();
        }
        if mods.ctrl && matches!(key, Key::Char('S') | Key::Enter) {
            self.save_raw_config();
            return true;
        }
        if key == Key::F(6) {
            self.config_editor.selected = None;
            self.config_editor.focus = Some(if self.config_editor.focus == Some(Side::Current) && layout.reference.is_some() { Side::Defaults } else { Side::Current });
            return true;
        }
        let Some(side) = self.config_editor.focus else {
            match (key, self.config_editor.selected) {
                (Key::Tab, _) => self.step_config_button(mods.shift),
                (Key::Enter | Key::Space, Some(button)) => {
                    self.swallow_char = key == Key::Space;
                    self.press_config_button(button);
                }
                (Key::Enter, None) => self.config_editor.focus = Some(Side::Current),
                _ => {}
            }
            return key != Key::Backspace;
        };
        let view = layout.view(side).expect("visible editor");
        let writable = side == Side::Current && self.config_editor.writable(self.config.read_only());
        if mods.ctrl && key == Key::Char('V') {
            if writable {
                let editor = &mut self.config_editor;
                editor.paste_sequence = editor.paste_sequence.wrapping_add(1);
                editor.pending_paste = Some(editor.paste_sequence);
                self.effects.push(Effect::RequestConfigPaste(editor.paste_sequence));
            }
            return true;
        }
        let editor = self.config_editor.editor_mut(side);
        if mods.ctrl && matches!(key, Key::Char('C') | Key::Char('X')) {
            if !editor.selection().is_empty() {
                self.effects.push(Effect::SetClipboard(crate::secret_mask::copy(&self.secret_patterns, editor.selected_text())));
                if key == Key::Char('X') && writable && editor.insert("") { self.config_editor.changed(); }
            }
        } else {
            let before = editor.selection();
            let changed = editor.key(key, mods, view.rows(), writable);
            editor.reveal_cursor(view.rows(), view.cols());
            if before != editor.selection() && !editor.selection().is_empty() {
                self.effects.push(Effect::SetPrimarySelection(crate::secret_mask::copy(&self.secret_patterns, editor.selected_text())));
            }
            if changed {
                if matches!(key, Key::Backspace | Key::Delete | Key::Enter | Key::Tab) {
                    self.config_editor.defer(self.clock());
                } else {
                    self.config_editor.changed();
                }
            }
        }
        true
    }

    fn config_buttons(&self) -> Vec<Button> {
        let located = self.config_path.is_some();
        let editor = &self.config_editor;
        [(Button::Save, editor.can_save(self.config.read_only())), (Button::Defaults, true), (Button::Reveal, located), (Button::Open, located), (Button::Reload, editor.can_reload())]
            .into_iter().filter_map(|(button, enabled)| enabled.then_some(button)).collect()
    }

    fn step_config_button(&mut self, backwards: bool) {
        let buttons = self.config_buttons();
        let editor = &mut self.config_editor;
        let at = editor.selected.and_then(|selected| buttons.iter().position(|button| *button == selected));
        let next = match at {
            Some(at) if backwards => at.checked_sub(1),
            Some(at) => Some(at + 1),
            None if backwards => buttons.len().checked_sub(1),
            None => Some(0),
        };
        editor.selected = next.and_then(|next| buttons.get(next).copied());
        if editor.selected.is_none() { editor.focus = Some(Side::Current); }
    }

    fn press_config_button(&mut self, button: Button) {
        match button {
            Button::Save => if self.config_editor.can_save(self.config.read_only()) { self.save_raw_config(); },
            Button::Defaults => self.config_editor.toggle_defaults(),
            Button::Reveal => self.effects.push(Effect::RevealConfigFile),
            Button::Open => self.effects.push(Effect::OpenConfigFile),
            Button::Reload => {
                self.config_editor.selected = None;
                self.config_editor.reset(true);
            }
        }
        self.dirty = true;
    }

    pub(crate) fn config_editor_primary_click(&mut self, x: f32, y: f32) -> bool {
        let Some(layout) = self.config_editor_layout() else { return false };
        if layout.hit(x, y) != Some(Side::Current) || !self.config_editor.writable(self.config.read_only()) { return false; }
        let editor = &mut self.config_editor;
        editor.focus = Some(Side::Current);
        let (row, col) = layout.file.position(x, y, &editor.file);
        editor.file.place_cursor(row, col, false);
        editor.paste_sequence = editor.paste_sequence.wrapping_add(1);
        editor.pending_paste = Some(editor.paste_sequence);
        self.effects.push(Effect::RequestPrimaryPaste(crate::input::PasteTarget::ConfigEditor(editor.paste_sequence)));
        self.dirty = true;
        true
    }

    pub(crate) fn config_editor_click(&mut self, x: f32, y: f32) -> bool {
        let Some(layout) = self.config_editor_layout() else { return false };
        self.config_editor.cancel_paste();
        self.config_editor.selected = None;
        let buttons = [(Button::Save, Some(layout.save)), (Button::Defaults, Some(layout.defaults)), (Button::Reveal, Some(layout.reveal)), (Button::Open, Some(layout.open)), (Button::Reload, layout.reload)];
        if let Some((button, _)) = buttons.into_iter().find(|(_, rect)| rect.is_some_and(|r| r.contains(x, y))) {
            self.press_config_button(button);
        } else if let Some(side) = layout.hit(x, y) {
            self.config_editor.focus = Some(side);
            self.config_editor.dragging = true;
            let editor = self.config_editor.editor_mut(side);
            let (row, col) = layout.view(side).unwrap().position(x, y, editor);
            editor.place_cursor(row, col, false);
        }
        true
    }

    pub(crate) fn config_editor_mouse_move(&mut self, x: f32, y: f32) -> bool {
        if !self.config_editor.dragging { return false; }
        let Some((side, view)) = self.config_editor.focus.and_then(|side| self.config_editor_layout()?.view(side).map(|view| (side, view))) else { return false };
        let editor = self.config_editor.editor_mut(side);
        if y < view.text.y { editor.scroll(-1, view.rows()); }
        if y >= view.text.bottom() { editor.scroll(1, view.rows()); }
        let (row, col) = view.position(x, y, editor);
        editor.place_cursor(row, col, true);
        self.dirty = true;
        true
    }

    pub(crate) fn config_editor_mouse_up(&mut self) -> bool {
        if !std::mem::take(&mut self.config_editor.dragging) { return false; }
        if let Some(side) = self.config_editor.focus {
            let text = self.config_editor.editor_mut(side).selected_text();
            if !text.is_empty() { self.effects.push(Effect::SetPrimarySelection(crate::secret_mask::copy(&self.secret_patterns, text))); }
        }
        true
    }

    pub(crate) fn config_editor_wheel(&mut self, dy: f32) -> bool {
        let Some(layout) = self.config_editor_layout() else { return false };
        if let Some(side) = layout.hit(self.mouse.0, self.mouse.1).or(self.config_editor.focus) {
            self.config_editor.editor_mut(side).scroll((-dy * 3.0).round() as isize, layout.view(side).unwrap().rows());
            self.dirty = true;
        }
        true
    }
}

#[cfg(test)]
#[path = "../test/config_editor.rs"]
mod tests;
