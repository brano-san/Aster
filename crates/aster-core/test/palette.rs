use super::*;
use crate::config::Config;
use crate::input::{Event, Key, Mods};
use crate::overlay::{Overlay, OverlayKind};
use crate::profile::Profile;
use std::sync::Arc;

fn app() -> App {
    crate::i18n::set_language("en");
    App::new(Config::default(), vec![Profile::new("shell", "Shell", "shell", &[])], true, None, Arc::new(|| {}))
}

#[test]
fn empty_project_reply_keeps_palette_storage_and_selection() {
    let mut a = app();
    a.open_default_tab();
    let pane = a.focused_pane().unwrap();
    a.panes.get_mut(&pane).unwrap().profile.cwd = Some("project".into());
    a.run(Action::CommandSelector);
    let id = a.take_effects().into_iter().find_map(|e| if let crate::app::Effect::ProjectCommands(id, _) = e { Some(id) } else { None }).unwrap();
    let o = a.overlay.as_mut().unwrap();
    o.set_query("Tab > Close other tabs");
    let ptr = o.items.as_ptr();
    let label = o.selected_pick().unwrap().label.clone();
    a.project_commands_loaded(id, Ok(None));
    let o = a.overlay.as_ref().unwrap();
    assert_eq!(o.items.as_ptr(), ptr);
    assert_eq!(o.selected_pick().unwrap().label, label);
    use crate::project_commands::{Catalog, Command, Identity};
    a.project_commands_loaded(id, Ok(Some(Catalog {
        identity: Identity { path: "project".into(), digest: "id".into() }, trusted: false,
        commands: vec![Command { name: "Build".into(), text: "build".into(), description: String::new() }],
    })));
    let o = a.overlay.as_ref().unwrap();
    assert!(o.items[1].disabled);
    assert_eq!(o.selected_pick().unwrap().label, label);
    assert_eq!(o.query, "Tab > Close other tabs");
}

#[test]
fn palette_includes_the_context_menu_paths_and_runs_the_same_action() {
    let mut a = app();
    a.open_default_tab();
    a.open_default_tab();
    for (parent, entries) in [("Tab", a.tab_menu_entries(a.active)), ("Terminal", a.terminal_menu_entries())] {
        for entry in entries {
            if let Entry::Item { label, action, enabled } = entry {
                assert_eq!(a.command_picks().iter().any(|p| p.label == format!("{parent} > {label}") && p.value == action.id()), enabled, "{label}");
            }
        }
    }
    a.run(Action::CommandSelector);
    let overlay = a.overlay.as_mut().unwrap();
    overlay.set_query("Tab > Close other tabs");
    assert_eq!(overlay.selected_value().as_deref(), Some("close-other-tabs"));
    a.on_event(Event::Key { key: Key::Enter, mods: Mods::NONE, pressed: true });
    assert_eq!(a.tabs.len(), 1);
}

#[test]
fn palette_search_finds_english_paths_in_russian_and_formats_nested_paths() {
    let mut a = app();
    a.open_default_tab();
    a.open_default_tab();
    crate::i18n::set_language("ru");
    let mut palette = Overlay::new(OverlayKind::Commands, a.command_picks());
    palette.set_query("Tab > Close other tabs");
    assert_eq!(palette.selected_pick().unwrap().label, "Вкладка > Закрыть другие вкладки");
    assert_eq!(menu_path(&["Tab", "Terminal"], "Copy", t), "Вкладка > Терминал > Копировать");
    crate::i18n::set_language("en");
}

#[test]
fn settings_run_buttons_and_picker_window_commands_are_listed_and_bindable() {
    use crate::settings::{Control, SETTINGS};
    let mut a = app();
    let mut actions: Vec<_> = SETTINGS.iter().filter(|setting| setting.for_this_os()).filter_map(|setting| match setting.control {
        Control::Run { action, .. } => Some(action.clone()),
        _ => None,
    }).collect();
    actions.extend([Action::ManageProfiles, Action::ClearRecentProfiles, Action::MinimizeWindow, Action::ToggleMaximize, Action::CloseWindow, Action::Tab(20)]);
    if cfg!(windows) {
        actions.push(Action::Quit);
    }
    let picks = a.command_picks();
    for action in actions {
        assert!(Action::all().any(|candidate| candidate == action), "{action:?}");
        assert_eq!(Action::from_id(&action.id()), Some(action.clone()));
        if let Action::DefaultTerminal(enable) = &action {
            use crate::default_terminal::State;
            assert!(!picks.iter().any(|pick| pick.value == action.id()));
            a.set_default_terminal_state(if *enable { State::Available } else { State::Selected });
            assert!(a.command_picks().iter().any(|pick| pick.value == action.id()));
        } else {
            assert_eq!(picks.iter().any(|pick| pick.value == action.id()), a.applicable(&action), "{action:?}");
        }
        let config = std::collections::BTreeMap::from([(action.id(), vec!["F8".to_owned()])]);
        let mut keymap = crate::keymap::Keymap::new(&config);
        assert_eq!(keymap.press(crate::keymap::Chord::parse("F8").unwrap()), crate::keymap::Outcome::Action(action));
    }
    a.note_recent("shell");
    a.run(Action::ClearRecentProfiles);
    assert!(a.recent.is_empty());
    a.run(Action::ManageProfiles);
    assert!(a.settings_open());
}

#[cfg(windows)]
#[test]
fn quit_uses_the_platforms_existing_application_exit_workflow() {
    let mut a = app();
    a.run(Action::Quit);
    assert!(a.take_effects().iter().any(|effect| matches!(effect, crate::app::Effect::Quit)));
}

#[test]
fn hiding_an_action_removes_its_palette_aliases_and_preserves_the_binding() {
    let mut a = app();
    a.open_default_tab();
    a.open_default_tab();
    let mut config = Config::parse("[palette]\nhidden-commands = ['close-other-tabs', 'profile.shell']\n[hotkeys]\nclose-other-tabs = ['F8']").unwrap();
    a.set_config(config.clone());
    let picks = a.command_picks();
    assert!(!picks.iter().any(|p| matches!(p.value.as_str(), "close-other-tabs" | "profile.shell")));
    assert!(picks.iter().any(|p| p.label == "Tab > Close"));
    assert_eq!(a.shortcut_text(Action::CloseOtherTabs), "F8");
    config.palette.hidden_commands.clear();
    a.set_config(config);
    assert_eq!(a.command_picks().iter().filter(|p| p.value == "close-other-tabs").count(), 2);
}

#[test]
fn snippets_match_name_tags_and_body_and_paste_only_into_the_focused_pane() {
    let mut a = app();
    let config = Config::parse("[snippets.'Working tree']\ntext = \"git status\\nnext\\n\"\ntags = ['repo-maintenance']").unwrap();
    a.set_config(config);
    a.open_default_tab();
    a.run(Action::SplitRight);
    a.run(Action::BroadcastToTab);
    let focus = a.focused_pane().unwrap();
    let other = a.tabs[a.active].root.panes()[0];
    a.run(Action::CommandSelector);
    let palette = a.overlay.as_mut().unwrap();
    for query in ["Working tree", "repo-maintenance", "git status"] {
        palette.set_query(query);
        assert_eq!(palette.selected_pick().unwrap().label, "Working tree");
    }
    a.on_event(Event::Key { key: Key::Enter, mods: Mods::NONE, pressed: true });
    a.on_event(Event::Char('\r'));
    assert_eq!(a.panes[&focus].queued, b"git status next");
    a.panes.get_mut(&focus).unwrap().queued.clear();
    a.focused_terminal().unwrap().lock().feed(b"\x1b[?2004h");
    a.run(Action::CommandSelector);
    a.overlay.as_mut().unwrap().set_query("Working tree");
    a.on_event(Event::Key { key: Key::Enter, mods: Mods { shift: true, ..Mods::NONE }, pressed: true });
    a.on_event(Event::Char('\r'));
    assert!(a.overlay.is_none());
    assert_eq!(a.panes[&focus].queued, b"\x1b[200~git status\rnext\x1b[201~\r");
    assert!(a.panes[&other].queued.is_empty());
}

#[test]
fn saving_selection_writes_a_new_named_snippet_to_the_config() {
    let mut a = app();
    a.set_config(Config::parse("[snippets.'echo abc']\ntext = 'keep me'\n[snippets.'echo abc (2)']\ntext = 'another'").unwrap());
    a.open_default_tab();
    let terminal = a.focused_terminal().unwrap();
    terminal.lock().feed(b"echo abc");
    terminal.lock().select_all();
    a.run(Action::SaveSelectionAsSnippet);
    assert_eq!(a.overlay.as_ref().unwrap().query, "echo abc");
    assert!(!a.take_effects().iter().any(|e| matches!(e, crate::app::Effect::SaveConfig(_))));
    terminal.lock().clear_selection();
    a.on_event(Event::Key { key: Key::Enter, mods: Mods::NONE, pressed: true });
    let saved = a.take_effects().into_iter().find_map(|effect| match effect {
        crate::app::Effect::SaveConfig(text) => Some(Config::parse(&text).unwrap()),
        _ => None,
    }).unwrap();
    assert_eq!(saved.snippets["echo abc"].text, "keep me");
    assert_eq!(saved.snippets["echo abc (3)"].text, "echo abc");
}

#[test]
fn snippet_name_can_be_edited_or_cancelled_and_prefills_sixty_characters() {
    let mut a = app();
    a.open_default_tab();
    let text = "э".repeat(70);
    let terminal = a.focused_terminal().unwrap();
    terminal.lock().feed(text.as_bytes());
    terminal.lock().select_all();
    a.run(Action::SaveSelectionAsSnippet);
    assert_eq!(a.overlay.as_ref().unwrap().query, "э".repeat(60));
    a.on_event(Event::Key { key: Key::Escape, mods: Mods::NONE, pressed: true });
    assert!(a.overlay.is_none());
    assert!(a.config.snippets.is_empty());
    a.run(Action::SaveSelectionAsSnippet);
    a.overlay.as_mut().unwrap().set_query("my name");
    a.on_event(Event::Key { key: Key::Enter, mods: Mods::NONE, pressed: true });
    assert_eq!(a.config.snippets["my name"].text, text);
}

#[test]
fn bracketed_snippet_input_preserves_lines_without_a_final_enter_or_control_bytes() {
    let mut a = app();
    a.set_config(Config::parse("[snippets.Script]\ntext = \"one\\ntwo\\u0017\\r\\n\"").unwrap());
    a.open_default_tab();
    a.focused_terminal().unwrap().lock().feed(b"\x1b[?2004h");
    a.run(Action::CommandSelector);
    a.overlay.as_mut().unwrap().set_query("Script");
    a.on_event(Event::Key { key: Key::Enter, mods: Mods::NONE, pressed: true });
    a.on_event(Event::Char('\r'));
    assert_eq!(a.panes[&a.focused_pane().unwrap()].queued, b"\x1b[200~one\rtwo \x1b[201~");
}

#[test]
fn open_palette_refreshes_profile_commands_when_visibility_changes() {
    let mut a = app();
    a.run(Action::CommandSelector);
    a.overlay.as_mut().unwrap().set_query("Shell");
    let mut config = a.config.clone();
    for visible in [false, true] {
        config.builtin_profiles.show = visible;
        a.set_config(config.clone());
        let overlay = a.overlay.as_ref().unwrap();
        assert_eq!(overlay.query, "Shell");
        assert_eq!(overlay.items.iter().any(|p| p.value == "profile.shell"), visible);
    }
}

#[test]
fn the_palette_does_not_offer_to_open_itself() {
    let mut a = app();
    a.open_default_tab();
    a.run(Action::CommandSelector);
    let selected = a.overlay.as_ref().unwrap().selected_value().unwrap();
    assert_ne!(selected, Action::CommandSelector.id());
    assert!(a.command_picks().iter().all(|p| p.value != Action::CommandSelector.id()));
}

#[test]
fn the_applications_menu_is_offered_only_where_it_exists() {
    let picks = app().command_picks();
    assert_eq!(picks.iter().any(|pick| pick.value.ends_with("applications-menu")), cfg!(target_os = "linux"));
}

#[test]
fn the_palette_hands_a_query_over_to_the_settings_search() {
    let mut a = app();
    a.run(Action::CommandSelector);
    let labels = |a: &App| { let o = a.overlay.as_ref().unwrap(); o.shown.iter().map(|(i, _)| o.items[*i].label.clone()).collect::<Vec<_>>() };
    let row = "Search settings for “cursor blink zz”";
    assert!(!labels(&a).iter().any(|label| label.starts_with("Search settings for")));
    a.overlay.as_mut().unwrap().set_query("tab");
    assert!(labels(&a).len() > 1 && labels(&a).last().unwrap() == "Search settings for “tab”");
    a.overlay.as_mut().unwrap().set_query("cursor blink zz");
    assert_eq!(labels(&a), [row]);
    a.refresh_dynamic_commands();
    assert_eq!(labels(&a), [row]);
    let items = std::mem::take(&mut a.overlay.as_mut().unwrap().items);
    a.overlay.as_mut().unwrap().replace_results(items);
    assert_eq!(labels(&a), [row]);
    a.overlay.as_mut().unwrap().set_query("ctrl-shift-p");
    a.on_event(Event::Key { key: Key::Enter, mods: Mods::NONE, pressed: true });
    let page = a.settings.as_ref().unwrap();
    assert!(a.overlay.is_none() && page.query == "ctrl-shift-p" && page.searching());
    assert_eq!(page.shortcut(page.shown[0]), Some(Action::CommandSelector));
}

#[test]
fn a_long_query_is_shortened_in_its_row_and_searched_whole() {
    let mut a = app();
    a.run(Action::CommandSelector);
    let query = "ю".repeat(5000);
    a.overlay.as_mut().unwrap().set_query(&query);
    let overlay = a.overlay.as_ref().unwrap();
    let pick = &overlay.items[overlay.shown[0].0];
    assert_eq!(pick.label, format!("Search settings for “{}…”", "ю".repeat(120)));
    assert_eq!(pick.value, query);
}
