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

#[test]
fn snippet_catalog_preserves_selected_name_on_insert() {
    let config = Config::parse("[snippets.b]\ntext='chosen'\ntags=['Тег']\n[snippets.c]\ntext='other'\ntags=['Тег']").unwrap();
    let mut a = crate::support::ready(config);
    a.toggle_snippet_panel();
    a.chrome = a.tab_chrome();
    a.snippet_filter_text("ТЕГ");
    let mut config = a.config.clone();
    config.snippets.insert("a".into(), config.snippets["c"].clone());
    a.set_config(config.clone());
    let run = Mods { shift: true, ..Mods::NONE };
    a.snippet_key(Key::Enter, run);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Write { bytes, .. } if bytes == b"chosen\r")));
    config.snippets.remove("b");
    a.set_config(config);
    a.snippet_key(Key::Enter, run);
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::Write { .. })));
    a.snippet_key(Key::Backspace, Mods::NONE);
    a.snippet_key(Key::Enter, run);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Write { bytes, .. } if bytes == b"other\r")));
}

#[test]
fn snippet_draft_survives_reload_conflicts() {
    for case in 0..5 {
        let config = Config::parse("[snippets.check]\ntext='old'").unwrap();
        let mut a = crate::support::ready(config);
        a.snippet_menu_action("check".into(), Action::Settings);
        let editor = &mut a.paste_editor.as_mut().unwrap().editor;
        let ctrl = Mods { ctrl: true, ..Mods::NONE };
        editor.key(Key::Char('A'), ctrl, 1, true);
        editor.replace_selection("draft");
        let mut config = a.config.clone();
        match case {
            0 => { config.snippets.clear(); }
            1 => { let old = config.snippets.remove("check").unwrap(); config.snippets.insert("renamed".into(), old); }
            2 => config.snippets.get_mut("check").unwrap().text = "changed".into(),
            3 => config.version += 100,
            _ => config.snippets.get_mut("check").unwrap().tags.push("new".into()),
        }
        a.set_config(config.clone());
        a.take_effects();
        a.paste_editor_event(&crate::input::Event::Key { key: Key::Enter, mods: ctrl, pressed: true });
        let saved = a.take_effects().iter().any(|e| matches!(e, Effect::SaveConfig(_)));
        assert_eq!(saved, case == 4);
        if case == 4 {
            assert!(a.paste_editor.is_none());
            assert_eq!(a.config.snippets["check"].text, "draft");
            assert_eq!(a.config.snippets["check"].tags, ["new"]);
        } else {
            assert_eq!(a.config.snippets, config.snippets);
            let editor = &mut a.paste_editor.as_mut().unwrap().editor;
            assert_eq!(editor.text(), "draft");
            editor.key(Key::Char('Z'), ctrl, 1, true);
            assert_eq!(editor.text(), "old");
        }
    }
}

#[test]
fn an_empty_collection_explains_how_to_add_the_first_snippet() {
    let mut a = crate::support::ready(Config::default());
    a.toggle_snippet_panel();
    let mut g = aster_gfx::text::Gfx::new(crate::support::Mono, 512);
    let mut lines = |a: &mut App| {
        a.frame(&mut g, false);
        let geo = a.snippet_geometry().unwrap();
        let top = geo.filter.bottom();
        g.dl.instances.iter().filter(|i| i.kind == aster_gfx::render::kind::GLYPH && i.rect[0] >= geo.rect.x && i.rect[1] >= top)
            .map(|i| i.rect[1] as i32).collect::<std::collections::BTreeSet<_>>().len()
    };
    assert!(lines(&mut a) > 2);
    a.snippet_filter_text("zzz");
    assert_eq!(lines(&mut a), 1);
}

#[test]
fn the_menu_key_opens_the_menu_of_the_selected_snippet() {
    let config = Config::parse("[snippets.check]\ntext='test'\n[snippets.info]\ntext='info'\n").unwrap();
    let mut a = crate::support::ready(config);
    a.run(Action::ToggleSnippetsPanel);
    a.chrome = a.tab_chrome();
    a.snippet_key(Key::End, Mods::NONE);
    crate::support::press(&mut a, Key::Apps, Mods::NONE);
    assert_eq!(a.menu.as_ref().unwrap().snippet.as_deref(), Some("info"));
}
