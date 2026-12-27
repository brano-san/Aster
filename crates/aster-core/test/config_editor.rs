use super::*;
use crate::input::{Event, MouseButton};
use crate::keymap::Action;
use std::sync::Arc;

const ORIGINAL: &str = "version = 1\n[terminal]\nfont-size = 16\n";
const CHANGED: &str = "version = 1\n[terminal]\nfont-size = 19\n";
const CTRL: Mods = Mods { ctrl: true, ..Mods::NONE };

fn key(app: &mut App, key: Key) {
    app.on_event(Event::Key { key, mods: CTRL, pressed: true });
}

fn click(app: &mut App, rect: Rect) {
    let (x, y) = (rect.x + 4.0, rect.y + 4.0);
    app.on_event(Event::MouseDown { x, y, button: MouseButton::Left, clicks: 1 });
    app.on_event(Event::MouseUp { x, y, button: MouseButton::Left });
}

fn open() -> App {
    let mut app = App::new(Config::parse(ORIGINAL).unwrap(), Vec::new(), true, None, Arc::new(|| {}));
    app.set_viewport(1100, 700, 1.0);
    app.chrome = app.tab_chrome();
    app.set_config_path(Some("data/config.toml".into()));
    app.set_config_editor_source(Ok(Some(ORIGINAL.into())));
    app.run(Action::Settings);
    key(&mut app, Key::PageUp);
    let file = app.config_editor_layout().unwrap().file.text;
    click(&mut app, file);
    app.take_effects();
    app
}

fn replace(app: &mut App, text: &str) {
    key(app, Key::Char('A'));
    app.on_event(Event::Pasted(text.into()));
}

#[test]
fn invalid_edits_disable_saving_and_undo_restores_the_document() {
    let mut app = open();
    replace(&mut app, "[terminal]\nfont-size = ]");
    assert_eq!(app.config_editor.save_label(), "Syntax error");
    assert_eq!(app.config_editor.error_line(), Some(1));
    assert!(app.config_editor.status(&app.config).0.contains("Line 2, column 13"));
    key(&mut app, Key::Char('S'));
    assert!(!app.take_effects().iter().any(|e| matches!(e, Effect::SaveRawConfig { .. })));
    key(&mut app, Key::Char('Z'));
    assert_eq!(app.config_editor.file.text(), ORIGINAL);
    replace(&mut app, CHANGED);
    key(&mut app, Key::Char('S'));
    assert!(app.take_effects().iter().any(|e| matches!(e, Effect::SaveRawConfig { text, expected } if text == CHANGED && expected.as_deref() == Some(ORIGINAL))));
    assert_eq!(app.config.terminal.font_size, 16.0);
}

#[test]
fn the_defaults_pane_can_be_copied_and_does_not_accept_paste() {
    let mut app = open();
    let defaults = app.config_editor_layout().unwrap().defaults;
    click(&mut app, defaults);
    let reference = app.config_editor_layout().unwrap().reference.unwrap();
    click(&mut app, reference.text);
    replace(&mut app, "discard");
    key(&mut app, Key::Char('X'));
    let text = Config::defaults_text();
    assert!(app.take_effects().iter().any(|e| matches!(e, Effect::SetClipboard(value) if value == &text)));
    assert_eq!(app.config_editor.defaults.as_ref().unwrap().text(), text);
    assert_eq!(app.config_editor.file.text(), ORIGINAL);
}

#[test]
fn a_failed_editor_save_keeps_the_draft_until_retry_or_explicit_reload() {
    let mut app = open();
    replace(&mut app, CHANGED);
    key(&mut app, Key::Char('S'));
    app.take_effects();
    app.on_event(Event::CloseRequested);
    assert!(!app.take_effects().iter().any(|e| matches!(e, Effect::Close)));
    app.config_editor_failed("denied".into());
    app.on_event(Event::CloseRequested);
    assert!(!app.take_effects().iter().any(|e| matches!(e, Effect::Close)));
    assert_eq!(app.config_editor.file.text(), CHANGED);
    let reload = app.config_editor_layout().unwrap().reload.unwrap();
    click(&mut app, reload);
    assert_eq!(app.config_editor.file.text(), ORIGINAL);
    app.on_event(Event::CloseRequested);
    assert!(app.take_effects().iter().any(|e| matches!(e, Effect::Close)));
}

#[test]
fn disk_conflicts_keep_the_draft_until_an_explicit_reload() {
    let mut app = open();
    replace(&mut app, CHANGED);
    let updated = "version = 1\n[terminal]\nfont-size = 21\n";
    app.set_config_editor_source(Ok(Some(updated.into())));
    assert_eq!(app.config_editor.file.text(), CHANGED);
    assert!(!app.config_editor.can_save(false));
    let reload = app.config_editor_layout().unwrap().reload.unwrap();
    click(&mut app, reload);
    assert_eq!(app.config_editor.file.text(), updated);
    key(&mut app, Key::Char('Z'));
    assert_eq!(app.config_editor.file.text(), CHANGED);
    key(&mut app, Key::Char('S'));
    assert!(app.take_effects().iter().any(|e| matches!(e, Effect::SaveRawConfig { text, expected } if text == CHANGED && expected.as_deref() == Some(updated))));
}

#[test]
fn a_bound_clipboard_reply_edits_only_the_current_document() {
    let mut app = open();
    key(&mut app, Key::Char('V'));
    let target = app.take_effects().into_iter().find_map(|effect| match effect {
        Effect::RequestConfigPaste(id) => app.bind_paste(Some(crate::input::PasteTarget::ConfigEditor(id))),
        _ => None,
    }).unwrap();
    app.on_event(target.event("insert".into()));
    assert!(app.config_editor.file.text().contains("insert"));
}

#[test]
fn a_delayed_clipboard_reply_cannot_insert_after_leaving_the_editor() {
    let mut app = open();
    key(&mut app, Key::Char('V'));
    let request = app.take_effects().into_iter().find_map(|effect| match effect {
        Effect::RequestConfigPaste(request) => Some(request),
        _ => None,
    }).unwrap();
    key(&mut app, Key::PageDown);
    key(&mut app, Key::PageUp);
    let file = app.config_editor_layout().unwrap().file.text;
    click(&mut app, file);
    app.on_event(Event::ConfigEditorPasted { request, text: "delayed".into() });
    assert_eq!(app.config_editor.file.text(), ORIGINAL);
}

#[test]
fn typing_defers_validation_and_ignores_outdated_results() {
    let mut editor = ConfigEditor::default();
    editor.receive(Some(ORIGINAL.replace('\n', "\r\n")));
    let now = std::time::Instant::now();
    for _ in 0..100 {
        assert!(editor.file.insert(" "));
        editor.defer(now);
    }
    let (wake, ready) = std::sync::mpsc::channel();
    let wake: crate::app::Wake = Arc::new(move || wake.send(()).unwrap());
    assert!(!editor.poll(now, &wake));
    assert!(editor.checking.is_none());
    assert!(!editor.can_save(false));
    let due = editor.deadline().unwrap();
    assert!(!editor.poll(due, &wake));
    assert!(editor.deadline().is_none());
    assert!(editor.file.insert("]"));
    editor.defer(due);
    ready.recv().unwrap();
    assert!(!editor.poll(due, &wake));
    assert!(!editor.can_save(false));
    let next = editor.deadline().unwrap();
    assert!(!editor.poll(next, &wake));
    ready.recv().unwrap();
    assert!(editor.poll(next, &wake));
    assert!(editor.error_line().is_some());
    assert!(!editor.can_save(false));
}

#[test]
fn immediate_save_checks_current_revision_and_preserves_crlf() {
    let mut app = open();
    let original = ORIGINAL.replace('\n', "\r\n");
    app.set_config_editor_source(Ok(Some(original.clone())));
    app.config_editor.focus = Some(Side::Current);
    app.config_editor_text(" ");
    assert!(app.config_editor.pending());
    key(&mut app, Key::Char('S'));
    let expected_text = app.config_editor.file.text().replace('\n', "\r\n");
    assert!(app.take_effects().into_iter().any(|e| matches!(e, Effect::SaveRawConfig { text, expected } if text == expected_text && expected == Some(original.clone()))));
}

#[test]
fn disabled_save_does_not_validate_or_write_but_shortcut_saves_once() {
    let mut app = open();
    app.config_editor.focus = Some(Side::Current);
    app.config_editor.file.place_cursor(0, 0, false);
    app.config_editor_text(" ");
    let save = app.config_editor_layout().unwrap().save;
    assert!(!app.config_editor.can_save(false));
    click(&mut app, save);
    assert!(app.config_editor.pending());
    assert!(!app.take_effects().iter().any(|e| matches!(e, Effect::SaveRawConfig { .. })));
    key(&mut app, Key::Char('S'));
    assert_eq!(app.take_effects().iter().filter(|e| matches!(e, Effect::SaveRawConfig { .. })).count(), 1);
}

#[test]
fn closed_settings_only_load_latest_clean_source_on_open() {
    let mut app = App::new(Config::default(), Vec::new(), true, None, Arc::new(|| {}));
    app.set_config_editor_source(Ok(Some(ORIGINAL.into())));
    app.set_config_editor_source(Ok(Some(CHANGED.into())));
    assert_eq!(app.config_editor.revision, 0);
    assert_eq!(app.config_editor.file.text(), "");
    app.run(Action::Settings);
    assert_eq!(app.config_editor.revision, 1);
    assert_eq!(app.config_editor.file.text(), CHANGED);
    app.config_editor.file.insert(" ");
    app.config_editor.changed();
    app.settings = None;
    app.set_config_editor_source(Ok(Some(ORIGINAL.into())));
    assert!(app.config_editor.conflict());
    assert!(!app.config_editor.deferred);
    assert!(app.config_editor.file.text().contains("19"));
}

#[test]
fn the_buttons_are_reached_and_pressed_from_the_keyboard() {
    let mut app = open();
    let press = |app: &mut App, key: Key, mods: Mods| app.on_event(Event::Key { key, mods, pressed: true });
    replace(&mut app, CHANGED);
    let updated = "version = 1\n[terminal]\nfont-size = 21\n";
    app.set_config_editor_source(Ok(Some(updated.into())));
    press(&mut app, Key::Escape, Mods::NONE);
    assert!(app.settings_open() && app.config_editor.focus.is_none());
    let mut order = Vec::new();
    loop {
        press(&mut app, Key::Tab, Mods::NONE);
        let Some(button) = app.config_editor.selected else { break };
        order.push(button);
    }
    assert_eq!(order, [Button::Defaults, Button::Reveal, Button::Open, Button::Reload]);
    assert_eq!(app.config_editor.focus, Some(Side::Current));
    assert_eq!(app.config_editor.file.text(), CHANGED);
    press(&mut app, Key::Escape, Mods::NONE);
    press(&mut app, Key::Tab, Mods { shift: true, ..Mods::NONE });
    assert_eq!(app.config_editor.selected, Some(Button::Reload));
    press(&mut app, Key::Enter, Mods::NONE);
    assert_eq!(app.config_editor.file.text(), updated);
    press(&mut app, Key::Tab, Mods::NONE);
    press(&mut app, Key::Space, Mods::NONE);
    app.on_event(Event::Char(' '));
    assert!(app.config_editor.defaults.is_some());
    assert!(app.settings.as_ref().unwrap().query.is_empty());
    press(&mut app, Key::Tab, Mods::NONE);
    app.take_effects();
    press(&mut app, Key::Enter, Mods::NONE);
    assert!(app.take_effects().iter().any(|e| matches!(e, Effect::RevealConfigFile)));
}

#[test]
fn leaving_the_page_forgets_the_selected_button() {
    let mut a = open();
    a.config_editor.focus = None;
    a.config_editor.selected = Some(Button::Reveal);
    let page = a.settings.as_ref().unwrap().page;
    a.show_settings_page(page - 1);
    a.show_settings_page(page);
    assert_eq!(a.config_editor.selected, None);
}

#[test]
fn unknown_keys_are_named_and_do_not_block_saving() {
    let mut editor = ConfigEditor::default();
    editor.receive(Some("[terminal]\nscrolback-lines = 5\n".into()));
    let (status, warning) = editor.status(&Config::default());
    assert!(warning && status.contains("terminal.scrolback-lines"), "{status}");
    editor.file.insert("[mouse]\nwheel-lines = 4\n");
    editor.changed();
    assert!(editor.can_save(false));
}
