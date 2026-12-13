use super::*;
use crate::app::Effect;
use crate::config::Config;
use crate::profile::Profile;
use std::sync::Arc;

#[test]
fn snippet_panel_filters_pastes_runs_and_saves_confirmed_changes() {
    let config = Config::parse("[snippets.check]\ntext='test'\ntags=['build']\n[snippets.info]\ntext='info'\n").unwrap();
    let mut a = App::new(config, vec![Profile::new("local:a", "A", "shell", &[])], true, None, Arc::new(|| {}));
    a.set_viewport(1000, 700, 1.0);
    a.open_default_tab();
    let id = a.focused_pane().unwrap();
    a.panes.get_mut(&id).unwrap().pending = None;
    a.run(Action::ToggleSnippetsPanel);
    a.chrome = a.tab_chrome();
    assert_eq!(a.chrome.snippets.x, a.chrome.content.right());
    a.snippet_filter_text("TEST");
    assert_eq!(a.snippet_panel.as_ref().unwrap().names, ["check"]);
    a.snippet_panel.as_mut().unwrap().query.clear();
    a.snippet_filter_text("BUILD");
    let panel = a.snippet_panel.as_ref().unwrap();
    assert_eq!(panel.names, ["check"]);
    a.snippet_key(Key::Enter, Mods::NONE);
    a.snippet_key(Key::Enter, Mods { shift: true, ..Mods::NONE });
    let writes: Vec<_> = a.take_effects().into_iter().filter_map(|e| if let Effect::Write { bytes, .. } = e { Some(bytes) } else { None }).collect();
    assert_eq!(writes, [b"test".to_vec(), b"test\r".to_vec()]);
    a.snippet_menu_action("check".into(), Action::RenameTab);
    a.choose(OverlayKind::RenameSnippet, "verify".into());
    assert_eq!(a.config.snippets["verify"].tags, ["build"]);
    a.snippet_menu_action("verify".into(), Action::Settings);
    a.paste_editor.as_mut().unwrap().editor = crate::text_editor::TextEditor::verbatim("line1\nline2".into());
    a.paste_editor_event(&crate::input::Event::Key { key: Key::Enter, mods: Mods { ctrl: true, ..Mods::NONE }, pressed: true });
    assert_eq!(a.config.snippets["verify"].text, "line1\nline2");
    a.snippet_menu_action("verify".into(), Action::CloseTab);
    a.choose(OverlayKind::DeleteSnippet, "No".into());
    assert!(a.config.snippets.contains_key("verify"));
    a.snippet_menu_action("verify".into(), Action::CloseTab);
    a.choose(OverlayKind::DeleteSnippet, "Yes".into());
    assert!(!a.config.snippets.contains_key("verify"));
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::SaveConfig(_))));
}

#[test]
fn closing_an_unrelated_pane_preserves_the_document_editor() {
    let mut a = App::new(Config::default(), vec![Profile::new("local:a", "A", "shell", &[])], true, None, Arc::new(|| {}));
    a.open_default_tab();
    a.open_default_tab();
    a.edit_snippet("name".into(), "unsaved".into());
    a.close_tab(0);
    assert_eq!(a.paste_editor.as_ref().unwrap().editor.text(), "unsaved");
}
