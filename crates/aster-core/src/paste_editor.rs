use crate::app::{App, Effect};
use crate::config_editor::EditorView;
use crate::i18n::t;
use crate::input::{Event, Key, Mods, MouseButton, PasteTarget};
use crate::panes::PaneId;
use crate::text_editor::TextEditor;
use aster_gfx::render::Rect;

#[derive(Clone, Copy)]
pub(crate) enum Transform { Tabs, Strip, Join, Newlines, Trim }

impl Transform {
    pub const ALL: [Self; 5] = [Self::Tabs, Self::Strip, Self::Join, Self::Newlines, Self::Trim];

    pub fn label(self) -> &'static str {
        match self {
            Self::Tabs => t("Tabs to spaces"),
            Self::Strip => t("Strip final newline"),
            Self::Join => t("Join lines"),
            Self::Newlines => t("CRLF to LF"),
            Self::Trim => t("Trim each line"),
        }
    }

    fn apply(self, text: &str) -> String {
        match self {
            Self::Tabs => text.replace('\t', "    "),
            Self::Strip => text.strip_suffix("\r\n").or_else(|| text.strip_suffix(['\r', '\n'])).unwrap_or(text).to_owned(),
            Self::Join => crate::paste::one_line(text),
            Self::Newlines => text.replace("\r\n", "\n"),
            Self::Trim => {
                let mut result = String::with_capacity(text.len());
                for line in text.split_inclusive(['\r', '\n']) {
                    let body = line.trim_end_matches(['\r', '\n']);
                    result.push_str(body.trim());
                    result.push_str(&line[body.len()..]);
                }
                result
            }
        }
    }
}

pub(crate) enum Document {
    Snippet(crate::ui_target::Target<String, String>),
    Note(crate::workspace_panel::Id),
}

impl Document {
    pub fn title(&self) -> &str {
        match self { Self::Snippet(target) => &target.id, Self::Note(_) => crate::i18n::t("Edit workspace note") }
    }
}

pub(crate) struct PasteEditor {
    pub document: Option<Document>,
    pub targets: Vec<crate::paste_target::Recipient>,
    pub(crate) block_generation: Option<u64>,
    pub editor: TextEditor,
    pub focus: usize,
    pub numbers: [String; 2],
    pub cell_width: f32,
    request: Option<u64>,
    pub(crate) dragging: bool,
}

pub(crate) struct Layout {
    pub frame: Rect,
    pub view: EditorView,
    pub controls: [Rect; 9],
}

impl PasteEditor {
    pub fn title(&self) -> &str {
        self.document.as_ref().map_or_else(|| crate::i18n::t("Paste special…"), Document::title)
    }

    pub fn layout(&self, area: Rect, s: f32) -> Layout {
        let w = (680.0 * s).min((area.w - 16.0 * s).max(1.0));
        let h = (470.0 * s).min((area.h - 16.0 * s).max(1.0));
        let frame = Rect::new(area.x + (area.w - w) * 0.5, area.y + (area.h - h) * 0.5, w, h);
        let inner = frame.inset(12.0 * s, 12.0 * s);
        let gap = 6.0 * s;
        let button = (31.0 * s).min(inner.h * 0.12);
        let field = (52.0 * s).min(inner.h * 0.22);
        let footer = if self.document.is_some() { button + gap } else { button * 3.0 + field + gap * 4.0 };
        let view = EditorView::new(Rect::new(inner.x, inner.y, inner.w, (inner.h - footer).max(1.0)), s, self.cell_width.max(1.0));
        let row = |index: usize, count: usize, y, h| {
            let width = ((inner.w - (count - 1) as f32 * gap) / count as f32).max(1.0);
            Rect::new(inner.x + index as f32 * (width + gap), y, width, h)
        };
        let y = view.frame.bottom() + gap;
        let controls = std::array::from_fn(|i| match i {
            0..=6 if self.document.is_some() => Rect::default(),
            0..=2 => row(i, 3, y, button),
            3..=4 => row(i - 3, 2, y + button + gap, button),
            5..=6 => row(i - 5, 2, y + (button + gap) * 2.0, field),
            _ => row(i - 7, 2, inner.bottom() - button, button),
        });
        Layout { frame, view, controls }
    }
}

impl App {
    pub(crate) fn remove_paste_target(&mut self, pane: PaneId) {
        self.paste_editor.take_if(|editor| {
            editor.targets.retain(|target| target.pane != pane);
            editor.document.is_none() && editor.targets.is_empty()
        });
    }

    pub(crate) fn edit_snippet(&mut self, name: String, text: String) {
        let target = crate::ui_target::Target { id: name, revision: text.clone() };
        self.open_text_editor(text, Vec::new(), false, Some(Document::Snippet(target)));
    }

    pub(crate) fn edit_workspace_note(&mut self, id: crate::workspace_panel::Id, text: String) {
        self.open_text_editor(text, Vec::new(), false, Some(Document::Note(id)));
    }

    pub(crate) fn edit_paste(&mut self, text: String, targets: Vec<PaneId>, read_clipboard: bool) {
        if targets.is_empty() { return; }
        self.open_text_editor(text, targets, read_clipboard, None);
    }

    fn open_text_editor(&mut self, text: String, targets: Vec<PaneId>, read_clipboard: bool, document: Option<Document>) {
        self.paste_request = self.paste_request.wrapping_add(1);
        let request = read_clipboard.then_some(self.paste_request);
        self.paste_editor = Some(PasteEditor { targets: self.recipients(&targets), document, block_generation: None, editor: TextEditor::verbatim(text), focus: 0, numbers: ["0".into(), "0".into()], cell_width: 8.0 * self.ui(), request, dragging: false });
        if let Some(request) = request { self.push(Effect::RequestTargetedPaste(PasteTarget::PasteEditor(request))); }
        self.dirty = true;
    }

    pub(crate) fn editor_clipboard(&mut self, id: u64, text: String) {
        let s = self.ui();
        if let Some(editor) = self.paste_editor.as_mut().filter(|e| e.focus == 0 && e.request == Some(id)) {
            editor.request = None;
            editor.editor.replace_selection(&text);
            let view = editor.layout(self.chrome.content, s).view;
            editor.editor.reveal_cursor(view.rows(), view.cols());
            self.dirty = true;
        }
    }

    fn paste_control(&mut self, focus: usize) {
        let Some(editor) = self.paste_editor.as_mut() else { return };
        match focus {
            1..=5 => {
                editor.request = None;
                let next = Transform::ALL[focus - 1].apply(editor.editor.text());
                editor.editor.key(Key::Char('A'), Mods { ctrl: true, ..Mods::NONE }, 1, true);
                editor.editor.replace_selection(&next);
                editor.editor.place_cursor(0, 0, false);
                editor.editor.top = 0;
                editor.editor.left = 0;
            }
            8 | 9 => {
                let editor = self.paste_editor.take().unwrap();
                if let Some(document) = &editor.document {
                    if focus == 8 {
                        match document {
                            Document::Snippet(target) => {
                                if !self.save_snippet_text(target, editor.editor.text()) {
                                    self.paste_editor = Some(editor);
                                    return;
                                }
                            }
                            Document::Note(id) => if let Some(info) = self.workspace_info_mut(id) { info.note = editor.editor.text().into(); },
                        }
                    }
                } else if focus == 8 {
                    let chunk = editor.numbers[0].parse().unwrap_or(0);
                    let delay = editor.numbers[1].parse().unwrap_or(0);
                    let mut batch = crate::paste_stream::Batch::new(editor.editor.text(), chunk, delay);
                    for target in editor.targets {
                        let pane = target.pane;
                        if self.recipient(pane) != Some(target) { continue; }
                        if editor.block_generation.is_none_or(|generation| self.block_target_ready(pane, generation)) {
                            batch.send(self, pane);
                        }
                    }
                }
                self.show_next_clipboard_write();
            }
            _ => {}
        }
        self.dirty = true;
    }

    pub(crate) fn paste_editor_event(&mut self, event: &Event) -> bool {
        let s = self.ui();
        let Some(e) = self.paste_editor.as_mut() else { return false };
        let geo = e.layout(self.chrome.content, s);
        match *event {
            Event::Key { pressed: true, key, mods } => {
                self.swallow_control = matches!(key, Key::Enter | Key::Tab | Key::Escape | Key::Backspace);
                match key {
                    Key::Escape => self.paste_control(9),
                    Key::Enter if mods.ctrl => self.paste_control(8),
                    Key::Tab if e.document.is_some() => {
                        let order = [0, 8, 9];
                        let at = order.iter().position(|f| *f == e.focus).unwrap_or(0);
                        e.focus = order[(at + if mods.shift { 2 } else { 1 }) % 3];
                    }
                    Key::Tab => e.focus = (e.focus + if mods.shift { 9 } else { 1 }) % 10,
                    Key::Enter | Key::Space if e.focus != 0 => { let focus = e.focus; self.swallow_char = key == Key::Space; self.paste_control(focus); }
                    Key::Char('V') if mods.ctrl && e.focus == 0 => {
                        self.paste_request = self.paste_request.wrapping_add(1);
                        e.request = Some(self.paste_request);
                        self.effects.push(Effect::RequestTargetedPaste(PasteTarget::PasteEditor(self.paste_request)));
                    }
                    Key::Char('C' | 'X') if mods.ctrl && e.focus == 0 => {
                        let text = e.editor.selected_text().to_owned();
                        if !text.is_empty() {
                            self.effects.push(Effect::SetClipboard(crate::secret_mask::copy(&self.secret_patterns, &text)));
                            if key == Key::Char('X') { e.request = None; e.editor.replace_selection(""); }
                        }
                    }
                    Key::Backspace | Key::Delete if matches!(e.focus, 6 | 7) => { e.numbers[e.focus - 6].pop(); }
                    _ if e.focus == 0 => {
                        let before = e.editor.selection();
                        if e.editor.key(key, mods, geo.view.rows(), true) { e.request = None; }
                        if before != e.editor.selection() && !e.editor.selection().is_empty() {
                            self.effects.push(Effect::SetPrimarySelection(crate::secret_mask::copy(&self.secret_patterns, e.editor.selected_text())));
                        }
                        e.editor.reveal_cursor(geo.view.rows(), geo.view.cols());
                    }
                    _ => {}
                }
            }
            Event::Char(c) | Event::AltChar(c) if !c.is_control() => {
                if e.focus == 0 { e.request = None; e.editor.insert(&c.to_string()); e.editor.reveal_cursor(geo.view.rows(), geo.view.cols()); }
                if matches!(e.focus, 6 | 7) && c.is_ascii_digit() {
                    let number = &mut e.numbers[e.focus - 6];
                    if number == "0" { number.clear(); }
                    if number.len() < 9 { number.push(c); }
                }
            }
            Event::Pasted(ref text) if e.focus == 0 => { e.request = None; e.editor.replace_selection(text); e.editor.reveal_cursor(geo.view.rows(), geo.view.cols()); }
            Event::MouseDown { x, y, button: MouseButton::Middle, .. } if self.primary.enabled && geo.view.frame.contains(x, y) => {
                e.focus = 0;
                let (row, col) = geo.view.position(x, y, &e.editor);
                e.editor.place_cursor(row, col, false);
                self.paste_request = self.paste_request.wrapping_add(1);
                e.request = Some(self.paste_request);
                self.effects.push(Effect::RequestPrimaryPaste(PasteTarget::PasteEditor(self.paste_request)));
            }
            Event::MouseDown { x, y, button: MouseButton::Left, .. } => {
                e.request = None;
                if geo.view.frame.contains(x, y) {
                    e.focus = 0;
                    e.dragging = true;
                    let (row, col) = geo.view.position(x, y, &e.editor);
                    e.editor.place_cursor(row, col, self.mouse_mods.shift);
                } else if let Some(i) = geo.controls.iter().position(|r| r.contains(x, y)) {
                    e.focus = i + 1;
                    self.paste_control(i + 1);
                }
            }
            Event::MouseMove { x, y } => {
                self.mouse = (x, y);
                if e.dragging {
                    let (row, col) = geo.view.position(x, y, &e.editor);
                    e.editor.place_cursor(row, col, true);
                }
            }
            Event::MouseUp { button: MouseButton::Left, .. } if std::mem::take(&mut e.dragging) => {
                if !e.editor.selection().is_empty() { self.effects.push(Effect::SetPrimarySelection(crate::secret_mask::copy(&self.secret_patterns, e.editor.selected_text()))); }
            }
            Event::Wheel { dy, .. } => e.editor.scroll((-3.0 * dy).round() as isize, geo.view.rows()),
            Event::PreciseWheel { dy, pixels_per_notch, .. } if pixels_per_notch > 0.0 => e.editor.scroll((-3.0 * dy / pixels_per_notch).round() as isize, geo.view.rows()),
            Event::Key { .. } | Event::Char(_) | Event::AltChar(_) | Event::MouseDown { .. } | Event::Pasted(_) | Event::Preedit(_) | Event::FilesDropped { .. } | Event::DroppedFiles(_) => {}
            _ => return false,
        }
        self.dirty = true;
        true
    }
}

pub(crate) fn progress_rect(pane: Rect, s: f32) -> (Rect, Rect) {
    let w = (200.0 * s).min(pane.w);
    let h = (26.0 * s).min(pane.h);
    let frame = Rect::new(pane.right() - w, pane.bottom() - h, w, h);
    (frame, Rect::new(frame.right() - h.min(w), frame.y, h.min(w), h))
}

#[cfg(test)]
#[path = "../test/paste_editor.rs"]
mod tests;
