use super::*;
use crate::config::Config;
use crate::input::{Event, Key, Mods};
use crate::keymap::Action;
fn app() -> App {
    crate::support::ready(Config::default())
}

fn request(a: &mut App) -> PasteTarget {
    a.request_paste();
    a.take_effects().into_iter().find_map(|e| if let Effect::RequestTargetedPaste(t) = e { Some(t) } else { None }).unwrap()
}

fn writes(a: &mut App) -> Vec<Vec<u8>> {
    a.take_effects().into_iter().filter_map(|e| if let Effect::Write { bytes, .. } = e { Some(bytes) } else { None }).collect()
}

fn insert(a: &mut App) {
    let target = request(a);
    a.on_event(target.event("abc".into()));
    assert!(a.active_field().unwrap().1.contains("abc"));
}

#[test]
fn closing_switching_or_restarting_a_pane_discards_text_and_images() {
    for case in 0..5 {
        let mut a = app();
        let pane = a.focused_pane().unwrap();
        let target = request(&mut a);
        let image = request(&mut a);
        assert!(a.wants_clipboard_image(image));
        match case {
            0 => a.close_pane(pane),
            1 => a.run(Action::SplitRight),
            2 => a.panes.get_mut(&pane).unwrap().generation += 1,
            3 => { a.on_event(Event::Focus(false)); a.on_event(Event::Focus(true)); }
            _ => { a.open_search(); a.take_effects(); a.close_search(); }
        }
        a.on_event(target.event("late".into()));
        a.clipboard_image(image, Ok("late.png".into()));
        assert!(writes(&mut a).is_empty());
        assert!(a.panes.values().all(|p| p.queued.is_empty()));
    }
}

#[test]
fn bracketed_and_line_input_are_checked_on_delivery() {
    let mut a = app();
    let pane = a.focused_pane().unwrap();
    let target = request(&mut a);
    a.panes[&pane].terminal.lock().feed(b"\x1b[?2004h");
    a.on_event(target.event("stale".into()));
    let target = request(&mut a);
    a.on_event(target.event("ok".into()));
    assert_eq!(writes(&mut a), [b"\x1b[200~ok\x1b[201~".to_vec()]);
    let target = request(&mut a);
    a.panes.get_mut(&pane).unwrap().profile.stream = Some(crate::profile::Stream { input: Some(InputMode::Line), ..Default::default() });
    a.on_event(target.event("stale".into()));
    let line = request(&mut a);
    a.on_event(line.event("line".into()));
    assert_eq!(writes(&mut a), [b"\x1b[200~line\x1b[201~".to_vec()]);
}

#[test]
fn password_and_terminal_requests_never_cross() {
    let mut a = app();
    let terminal = request(&mut a);
    a.prompt_config_unlock();
    a.on_event(terminal.event("stale".into()));
    let password = a.bind_paste(Some(PasteTarget::Vault(a.vault_input_id))).unwrap();
    a.vault_prompt = None;
    a.on_event(password.event("secret".into()));
    assert!(writes(&mut a).is_empty());
}

#[test]
fn search_palette_renames_and_file_prompts_have_distinct_sessions() {
    let mut a = app();
    let pane = a.focused_pane().unwrap();
    a.open_search();
    insert(&mut a);
    let late = request(&mut a);
    a.close_search();
    a.run(Action::CommandSelector);
    a.on_event(late.event("late".into()));
    assert!(a.overlay.as_ref().unwrap().query.is_empty());
    insert(&mut a);
    a.overlay = None;
    a.start_rename(0);
    insert(&mut a);
    a.rename = None;
    a.start_pane_rename(pane);
    insert(&mut a);
    a.pane_rename = None;
    a.files = Some(crate::files::FilesPage::new(pane, "host".into()));
    insert(&mut a);
    a.files.as_mut().unwrap().prompt = Some(crate::files::Prompt::GoTo(String::new()));
    insert(&mut a);
    let late = request(&mut a);
    a.files.as_mut().unwrap().prompt = Some(crate::files::Prompt::Upload(String::new()));
    a.on_event(late.event("late".into()));
    assert!(a.active_field().unwrap().1.is_empty());
}

#[test]
fn settings_and_nested_editors_reject_retargeting() {
    let mut a = app();
    a.run(Action::Settings);
    insert(&mut a);
    let late = request(&mut a);
    a.edit_profile_template("local");
    a.on_event(late.event("late".into()));
    assert!(!a.active_field().unwrap().1.contains("late"));
    insert(&mut a);
    a.settings.as_mut().unwrap().editor = None;
    a.create_profile_item("group");
    insert(&mut a);
    let page = a.settings.as_mut().unwrap();
    page.group_editor = None;
    page.scheme_editor = Some(crate::scheme_editor::SchemeEditor::new(None, "name".into(), aster_vt::Palette::default()));
    insert(&mut a);
}

#[test]
fn sidebars_inline_settings_and_extensions_have_separate_targets() {
    let mut a = app();
    a.config.appearance.profile_sidebar = true;
    a.chrome = a.tab_chrome();
    a.profile_sidebar.focus = crate::profile_sidebar::Focus::Filter;
    let target = request(&mut a);
    a.on_event(target.event("profile".into()));
    assert_eq!(a.profile_sidebar.query, "profile");
    let late = request(&mut a);
    a.toggle_snippet_panel();
    a.chrome = a.tab_chrome();
    a.on_event(late.event("late".into()));
    let target = request(&mut a);
    a.on_event(target.event("snippet".into()));
    assert_eq!(a.snippet_panel.as_ref().unwrap().query, "snippet");
    a.run(Action::Settings);
    let key = a.settings.as_ref().unwrap().current().unwrap().key;
    a.settings.as_mut().unwrap().editing = Some(crate::settings::InlineEdit::setting(&a.config, key, String::new()));
    insert(&mut a);
    let page = a.settings.as_mut().unwrap();
    page.show_page(crate::settings::PAGES.iter().position(|&p| p == crate::settings::EXTENSIONS).unwrap());
    page.extensions.editing = true;
    insert(&mut a);
    assert_eq!(a.settings.as_ref().unwrap().extensions.input, "abc");
}

#[test]
fn special_paste_and_forward_fields_reject_focus_changes() {
    let mut a = app();
    a.run(Action::PasteSpecial);
    let target = a.bind_paste(Some(PasteTarget::PasteEditor(a.paste_request))).unwrap();
    a.on_event(Event::Key { key: Key::Tab, mods: Mods::NONE, pressed: true });
    a.on_event(target.event("late".into()));
    assert!(a.paste_editor.as_ref().unwrap().editor.text().is_empty());
    a.paste_editor = None;
    let pane = a.focused_pane().unwrap();
    a.ssh_forwards.insert(pane, Vec::new());
    a.open_forward_form(pane);
    let target = request(&mut a);
    a.ssh_forward_form.as_mut().unwrap().focus = 2;
    a.on_event(target.event("late".into()));
    assert!(a.ssh_forward_form.as_ref().unwrap().fields[2].text().is_empty());
    a.ssh_forward_form = None;
    a.transfer_offered(pane, PaneTransfer::AwaitingFiles);
    let target = request(&mut a);
    a.on_event(target.event("file".into()));
    assert_eq!(a.offer(pane), Some("file"));
}

#[test]
fn a_busy_clipboard_shows_a_notice_for_the_current_paste_only() {
    let mut a = app();
    let stale = request(&mut a);
    let target = request(&mut a);
    a.clipboard_failed(target, &std::io::Error::new(std::io::ErrorKind::ResourceBusy, "busy"));
    assert_eq!(a.tab_toast.as_ref().map(|t| t.text.as_str()), Some("Another program is holding the clipboard; paste again"));
    a.tab_toast = None;
    a.clipboard_failed(target, &std::io::Error::other("again"));
    assert!(a.tab_toast.is_none());
    a.clipboard_failed(PasteTarget::ProgramClipboard { pane: a.focused_pane().unwrap(), generation: 0, selection: b'c', bell: false }, &std::io::Error::other("x"));
    assert!(a.tab_toast.is_none());
    a.clipboard_failed(stale, &std::io::Error::other("denied"));
    assert_eq!(a.tab_toast.as_ref().map(|t| t.text.as_str()), Some("Cannot read the clipboard: denied"));
}

#[test]
fn late_paste_stays_in_requested_parameter() {
    for case in 0..4 {
        let mut a = app();
        a.invoke_template(crate::parameters::Invocation::Paste { text: "{{host}} {{path}}".into(), run: false });
        let target = request(&mut a);
        let tab = Event::Key { key: Key::Tab, pressed: true, mods: Mods::NONE };
        match case {
            0 => a.on_event(tab),
            1 => a.choose(crate::overlay::OverlayKind::Parameters, "1".into()),
            2 => { a.on_event(tab.clone()); a.on_event(tab); }
            _ => {}
        }
        a.on_event(target.event("abc".into()));
        a.on_event(target.event("duplicate".into()));
        let o = a.overlay.as_ref().unwrap();
        assert_eq!(o.query, if case == 3 { "abc" } else { "" });
        assert!(o.items[1].hint.is_empty());
    }
}
