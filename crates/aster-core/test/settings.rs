use super::*;
use crate::input::{Key, Mods};
use crate::keymap::Chord;
use crate::shortcut_capture::Target;
use super::geometry::control_width;
use aster_gfx::render::Rect;
use super::catalog::{APPEARANCE, APPLICATION_SETTINGS};
use super::values::{DisplayEntry, LIST_FORMATS};
use super::catalog::{TERMINAL, SEARCH, WINDOW, SSH};
use crate::app::Effect;
use crate::input::Event;
use crate::keymap::Action;
use crate::profile::Profile;
use std::sync::Arc;

fn app() -> App {
    let mut alpha = Profile::new("local:a", "Alpha", "a.exe", &[]);
    alpha.env.insert("MARK".into(), "1".into());
    let profiles = vec![alpha, Profile::new("local:b", "Beta", "b.exe", &[])];
    let mut a = App::new(Config::default(), profiles, true, None, Arc::new(|| {}));
    a.set_viewport(1000, 700, 1.0);
    a
}

fn key(a: &mut App, k: Key) {
    a.on_event(Event::Key { key: k, mods: Mods::NONE, pressed: true });
}

use crate::support::typed;

fn saved(a: &mut App) -> Option<Config> {
    a.take_effects().into_iter().filter_map(|e| match e {
        Effect::SaveConfig(t) | Effect::SaveSchemeChange { text: t, .. } => Config::parse(&t).ok(),
        _ => None,
    }).next_back()
}

#[test]
fn every_setting_points_at_a_config_value_of_the_matching_type() {
    let config = Config::default();
    for s in SETTINGS.iter().filter(|s| !matches!(s.control, Control::Run { .. } | Control::ReadOnly(_))) {
        let value = get(&config, s.key).unwrap_or_else(|| panic!("{} is missing", s.key));
        let fits = match s.control {
            Control::Toggle => value.is_bool(),
            Control::Number { .. } | Control::Percent { .. } => value.is_integer() || value.is_float(),
            Control::Choice(_) | Control::Schemes | Control::Profiles | Control::Text | Control::Color | Control::Font { .. } => value.is_str(),
            Control::StringList => value.is_array(),
            Control::Table => value.is_table(),
            Control::Run { .. } | Control::ReadOnly(_) => unreachable!(),
        };
        assert!(fits, "{} holds {value:?}", s.key);
        if let Control::Choice(options) = s.control {
            assert!(options.iter().any(|(v, _)| Some(*v) == value.as_str()), "{} default is not an option", s.key);
        }
    }
}

#[test]
fn window_and_appearance_list_their_own_settings() {
    let keys = |name: &str| SETTINGS.iter().filter(|s| s.section == name).map(|s| s.key).collect::<Vec<_>>();
    assert_eq!(keys("Window"), ["appearance.opacity", "appearance.background-blur", "appearance.backdrop", "appearance.density", "appearance.window-frame", "appearance.tab-bar", "appearance.tab-index", "appearance.tab-icon", "appearance.tab-close-buttons", "appearance.tab-menu-button", "tab-rules-override-profile", "appearance.pane-titles", "panes.resize-step", "window.resize-overlay", "window.remember-geometry", "window.columns", "window.rows", "window.start-state", "power.keep-awake-commands", "panes.focus-follows-mouse", "appearance.profile-sidebar", "appearance.profile-sidebar-width", "appearance.tabs-in-fullscreen", "appearance.tab-width", "appearance.tab-bar-position", "appearance.mru-tabs", "appearance.cycle-tabs", "appearance.animations", "terminal.close-window-with-last-tab", "notifications.from-programs", "notifications.command-finished", "notifications.long-command-seconds", "notifications.activity", "notifications.activity-silence-seconds", "appearance.tray", "appearance.software-rendering"]);
    assert!(SETTINGS.iter().any(|s| s.key == "appearance.software-rendering" && s.restart));
    for key in ["terminal.font", "terminal.font-size", "terminal.line-padding", "terminal.padding-top", "terminal.padding-bottom", "terminal.padding-right", "terminal.padding-left", "terminal.cursor", "terminal.cursor-blink", "terminal.fallback-font", "appearance.ui-font"] {
        assert!(keys(APPEARANCE).contains(&key));
    }
    assert_eq!(&PAGES[..4], [SYSTEM, APPEARANCE, PROFILES, TERMINAL]);
    assert!(PAGES[4..PAGES.len() - 3].iter().filter(|&&name| name != EXTENSIONS).map(|name| name.to_ascii_lowercase()).is_sorted());
    assert!(PAGES.windows(2).any(|pages| pages == [SHORTCUTS, EXTENSIONS]));
    assert_eq!(&PAGES[PAGES.len() - 3..], [VAULT, SYNC, CONFIG_FILE]);
}

#[test]
fn config_sync_shows_the_active_backend_and_persists_parts_as_an_array() {
    use crate::sync::{Backend, Part as SyncPart};
    let mut a = app();
    a.open_settings();
    a.show_settings_page(PAGES.iter().position(|name| *name == SYNC).unwrap());
    let shown = |a: &App, key: &str| a.settings.as_ref().unwrap().shown.iter().any(|&i| SETTINGS.get(i).is_some_and(|s| s.key == key));
    assert!(!shown(&a, "sync.folder"));
    let mut config = a.config.clone();
    config.sync.backend = Backend::Folder;
    a.set_config(config);
    assert!(shown(&a, "sync.folder"));
    assert!(!shown(&a, "sync.repository"));
    assert!(!a.config.sync.parts.contains(&SyncPart::Vault));
    a.apply_setting("sync.parts.vault", Value::Boolean(true));
    let saved = saved(&mut a).unwrap();
    assert!(saved.sync.parts.contains(&SyncPart::Vault));
    assert!(saved.to_text().contains("parts = ["));
}

#[test]
fn disabling_a_sync_part_warns_that_the_snapshot_keeps_its_data() {
    let mut a = app();
    a.config.sync.backend = crate::sync::Backend::Git;
    a.open_settings();
    a.show_settings_page(PAGES.iter().position(|name| *name == SYNC).unwrap());
    for key in ["sync.parts.vault", "sync.parts.terminal"] {
        a.apply_setting(key, Value::Boolean(true));
        a.apply_setting(key, Value::Boolean(false));
        let notice = a.settings.as_ref().unwrap().notice.as_deref().unwrap();
        assert!(notice.contains("snapshot"));
        assert_eq!(notice.contains("vault"), key == "sync.parts.vault");
        a.apply_setting(key, Value::Boolean(true));
        assert!(a.settings.as_ref().unwrap().notice.is_none());
    }
}

#[test]
fn the_snapshot_warning_stays_in_view_after_wrapping() {
    let mut config = Config::default();
    config.sync.backend = crate::sync::Backend::Folder;
    config.sync.parts.push(crate::sync::Part::Vault);
    config.appearance.animations = crate::config::Animations::Off;
    let mut a = crate::support::ready(config);
    a.on_event(Event::Resized { width: 500, height: 520 });
    a.open_settings();
    a.show_settings_page(PAGES.iter().position(|name| *name == SYNC).unwrap());
    key(&mut a, Key::End);
    key(&mut a, Key::Enter);
    let mut g = aster_gfx::text::Gfx::new(crate::support::Mono, 512);
    a.frame(&mut g, false);
    let page = a.settings.as_ref().unwrap();
    assert_eq!(page.current().unwrap().key, "sync.parts.vault");
    let geo = a.settings_geometry().unwrap();
    let row = geo.rows.iter().find(|row| matches!(row.kind, RowKind::Item(n) if n == page.selected)).unwrap();
    assert!(row.rect.bottom() <= geo.list.bottom() + 1.0);
    assert_eq!(page.hint_rows[&page.current_item().unwrap()].concat(), page.notice.as_deref().unwrap());
}

#[test]
fn deleting_a_synced_config_requires_a_second_action() {
    use crate::sync::{Backend, Entry, Operation, View};
    use crate::sync_settings::Row as SyncRow;
    let mut a = app();
    let mut config = a.config.clone();
    config.sync.backend = Backend::Folder;
    config.sync.folder = "store".into();
    a.set_config(config);
    a.open_settings();
    a.show_settings_page(PAGES.iter().position(|name| *name == SYNC).unwrap());
    a.set_sync_view(View { entries: vec![Entry { name: "Shared".into(), machine: "Laptop".into(), modified: 1 }], ..Default::default() });
    let page = a.settings.as_mut().unwrap();
    page.selected = page.shown.iter().position(|&item| page.sync_row(item) == Some(SyncRow::Entry(0))).unwrap();
    a.take_effects();
    a.settings_key(Key::Delete, Mods::NONE);
    assert!(!a.take_effects().iter().any(|effect| matches!(effect, Effect::ConfigSync(Operation::Delete(_)))));
    a.settings_key(Key::Enter, Mods::NONE);
    assert!(a.take_effects().iter().any(|effect| matches!(effect, Effect::ConfigSync(Operation::Delete(name)) if name == "Shared")));
}

#[test]
fn opacity_uses_a_dropdown_and_keeps_keyboard_steps() {
    let mut a = app();
    a.chrome = a.tab_chrome();
    a.run(Action::Settings);
    typed(&mut a, "opacity");
    let page = a.settings.as_ref().unwrap();
    let selected = page.shown.iter().position(|&item| SETTINGS.get(item).is_some_and(|setting| setting.key == "appearance.opacity")).unwrap();
    let r = a.settings_geometry().unwrap().rows.into_iter().find(|r| r.kind == RowKind::Item(selected)).unwrap().control;
    let image_opacity = a.config().appearance.background_image_opacity;
    let (x, y) = (r.x + r.w * 0.5, r.y + r.h * 0.5);
    a.settings_click(x, y);
    assert!(!a.settings_geometry().unwrap().suggestions.is_empty());
    key(&mut a, Key::Home);
    key(&mut a, Key::Enter);
    assert!(a.config().appearance.opacity < 0.8);
    assert_eq!(a.config().appearance.background_image_opacity, image_opacity);
    let before = a.config().appearance.opacity;
    key(&mut a, Key::Right);
    assert!((a.config().appearance.opacity - before - 0.05).abs() < 0.001);
}

#[test]
fn image_fit_lists_all_modes_and_a_click_selects_the_mode() {
    let mut a = app();
    a.chrome = a.tab_chrome();
    a.run(Action::Settings);
    typed(&mut a, "background image fit");
    key(&mut a, Key::Enter);
    let geometry = a.settings_geometry().unwrap();
    let menu = a.settings.as_ref().unwrap().choice_menu.as_ref().unwrap();
    assert_eq!(menu.options.iter().map(|(value, _)| value.as_str().unwrap()).collect::<Vec<_>>(), ["cover", "contain", "stretch", "tile"]);
    let row = geometry.suggestions.iter().find(|(index, _)| *index == 3).unwrap().1;
    a.settings_click(row.x + row.w / 2.0, row.y + row.h / 2.0);
    assert_eq!(a.config().appearance.background_image_fit, crate::background::Fit::Tile);
    assert!(a.settings.as_ref().unwrap().choice_menu.is_none());
}

#[test]
fn blur_starts_at_zero_and_is_only_editable_below_full_opacity() {
    let mut a = app();
    a.chrome = a.tab_chrome();
    a.run(Action::Settings);
    typed(&mut a, "background blur");
    key(&mut a, Key::Enter);
    assert!(a.settings.as_ref().unwrap().choice_menu.is_none());
    assert_eq!(a.config().appearance.background_blur, 0.0);
    let mut config = a.config().clone();
    config.appearance.opacity = 0.75;
    a.set_config(config);
    key(&mut a, Key::Enter);
    assert!(a.settings.as_ref().unwrap().choice_menu.is_some());
    key(&mut a, Key::End);
    key(&mut a, Key::Enter);
    assert_eq!(saved(&mut a).unwrap().appearance.background_blur, 1.0);
}

#[test]
fn settings_section_headings_never_hide_rows() {
    let mut a = app();
    a.chrome = a.tab_chrome();
    a.run(Action::Settings);
    a.show_settings_page(PAGES.iter().position(|&page| page == WINDOW).unwrap());
    let geo = a.settings_geometry().unwrap();
    let heading = geo.rows.iter().find(|row| row.kind == RowKind::Section(WINDOW)).unwrap().rect;
    a.settings_click(heading.x + 15.0, heading.y + 18.0);
    assert_eq!(a.settings_geometry().unwrap().rows, geo.rows);
    a.on_event(Event::Key { key: Key::Up, mods: Mods { alt: true, ..Mods::NONE }, pressed: true });
    assert_eq!(a.settings_geometry().unwrap().rows, geo.rows);
    typed(&mut a, "opacity");
    assert!(a.settings_geometry().unwrap().rows.iter().any(|row| matches!(row.kind, RowKind::Item(_))));
}

#[test]
fn empty_font_input_offers_installed_families_on_open() {
    let mut a = app();
    a.chrome = a.tab_chrome();
    a.set_font_families(vec![], vec!["Interface Family".into()]);
    a.run(Action::Settings);
    typed(&mut a, "interface font");
    key(&mut a, Key::Enter);
    assert_eq!(a.settings.as_ref().unwrap().font_matches, ["Interface Family"]);
    assert!(!a.settings_geometry().unwrap().suggestions.is_empty());
}

#[test]
fn the_color_scheme_page_displays_the_same_font_sample_as_appearance() {
    let mut a = app();
    a.chrome = a.tab_chrome();
    a.run(Action::Settings);
    for section in [APPEARANCE, COLORS] {
        a.show_settings_page(PAGES.iter().position(|page| *page == section).unwrap());
        let geo = a.settings_geometry().unwrap();
        let sample = geo.font_sample.expect("font sample");
        assert!(sample.h > 0.0 && sample.bottom() <= geo.list.y);
        if let Some(bar) = geo.scheme_bar { assert!(sample.y >= bar.current.bottom()); }
    }
}

#[test]
fn settings_geometry_clamps_saved_scroll_to_the_new_viewport() {
    let mut page = SettingsPage::new();
    page.show_page(PAGES.iter().position(|&page| page == WINDOW).unwrap());
    page.scroll = 2000.0;
    let small = geometry(Rect::new(0.0, 0.0, 1000.0, 450.0), 1.0, &page);
    let large = geometry(Rect::new(0.0, 0.0, 1000.0, 1000.0), 1.0, &page);
    assert!(large.scroll < small.scroll);
    assert_eq!(large.rows.last().unwrap().rect.bottom(), large.list.bottom());
}

#[test]
fn restart_button_tracks_startup_changes_and_uses_the_restart_effect() {
    let mut a = app();
    a.chrome = a.tab_chrome();
    a.run(Action::Settings);
    assert!(a.settings_geometry().unwrap().restart.is_none());
    typed(&mut a, "terminal.open-on-start");
    key(&mut a, Key::Enter);
    assert!(!saved(&mut a).unwrap().terminal.open_on_start);
    let r = a.settings_geometry().unwrap().restart.unwrap();
    a.settings_click(r.x + 4.0, r.y + 4.0);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Restart)));
    key(&mut a, Key::Enter);
    assert!(a.settings_geometry().unwrap().restart.is_none());
}

#[test]
fn loading_a_newer_config_warns_and_settings_cannot_edit_it() {
    let mut a = app();
    let newer = Config::parse("version = 42\n[terminal]\nopen-on-start = false").unwrap();
    a.set_config(newer.clone());
    assert!(a.tab_toast.as_ref().unwrap().text.contains("42"));
    a.run(Action::Settings);
    typed(&mut a, "terminal.open-on-start");
    key(&mut a, Key::Enter);
    key(&mut a, Key::Home);
    key(&mut a, Key::Enter);
    assert!(saved(&mut a).is_none());
    assert_eq!(a.config(), &newer);
    assert!(a.settings_geometry().unwrap().restart.is_none());
}

#[test]
fn color_swatches_accept_only_complete_hex_colors() {
    assert_eq!(color_value(" #00Aaff "), Some(aster_gfx::render::Color::rgb(0x00aaff)));
    for text in ["", "red", "#fff", "#0088xx", "#0088ff99", "#+12345"] {
        assert!(color_value(text).is_none(), "{text}");
    }
}

#[test]
fn cursor_shape_can_be_picked_directly_from_its_dropdown() {
    let mut a = app();
    a.chrome = a.tab_chrome();
    a.run(Action::Settings);
    typed(&mut a, "cursor shape");
    let row = a.settings_geometry().unwrap().rows.into_iter().find(|r| matches!(r.kind, RowKind::Item(0))).unwrap();
    a.settings_click(row.control.right() - 2.0, row.control.y + 5.0);
    assert!(saved(&mut a).is_none());
    let choice = a.settings_geometry().unwrap().suggestions.iter().find(|(index, _)| *index == 2).unwrap().1;
    a.settings_click(choice.x + 2.0, choice.y + 2.0);
    assert_eq!(saved(&mut a).unwrap().terminal.cursor, crate::config::CursorStyle::Underline);
    key(&mut a, Key::Left);
    assert_eq!(saved(&mut a).unwrap().terminal.cursor, crate::config::CursorStyle::Beam);
}

#[test]
fn shortcut_capture_adds_without_duplicates_and_replaces_chords() {
    let mut a = app();
    let mut config = a.config().clone();
    config.hotkeys.insert("new-tab".into(), vec!["Ctrl-K Ctrl-C".into()]);
    a.set_config(config);
    select_shortcut(&mut a, "new tab");
    for _ in 0..2 {
        key(&mut a, Key::Insert);
        a.on_event(ctrl(Key::Char('J')));
        key(&mut a, Key::Enter);
    }
    assert_eq!(a.shortcut_text(Action::NewTab), "Ctrl-K Ctrl-C, Ctrl-J");
    key(&mut a, Key::Enter);
    a.on_event(ctrl(Key::Char('U')));
    key(&mut a, Key::Enter);
    assert_eq!(saved(&mut a).unwrap().hotkeys["new-tab"], ["Ctrl-U"]);
}

#[test]
fn shortcut_sequence_commits_on_inactivity_and_enter_can_be_the_whole_binding() {
    let mut a = app();
    select_shortcut(&mut a, "new tab");
    key(&mut a, Key::Enter);
    a.on_event(ctrl(Key::Char('K')));
    a.on_event(ctrl(Key::Char('C')));
    let due = a.shortcut_capture_deadline().unwrap();
    a.expire_shortcut_capture(due - std::time::Duration::from_millis(1));
    assert!(a.settings.as_ref().unwrap().capture.is_some());
    a.expire_shortcut_capture(due);
    assert_eq!(a.shortcut_text(Action::NewTab), "Ctrl-K Ctrl-C");
    key(&mut a, Key::Enter);
    key(&mut a, Key::Enter);
    assert_eq!(a.shortcut_text(Action::NewTab), "Enter");
}

#[test]
fn shortcut_conflicts_compare_the_entire_sequence() {
    let mut keys = std::collections::BTreeMap::new();
    for id in ["new-tab", "new-window"] { keys.insert(id.to_owned(), vec!["Ctrl-K Ctrl-C".to_owned()]); }
    let map = crate::keymap::Keymap::new(&keys);
    let seq = crate::keymap::parse_binding("Ctrl-K Ctrl-C").unwrap();
    assert_eq!(map.actions_for_binding(&seq).count(), 2);
    assert_eq!(map.actions_for_binding(&seq[..1]).count(), 0);
}

#[test]
fn shortcut_chips_wrap_and_keep_the_hint_below_all_bindings() {
    let bindings = vec!["Ctrl-K Ctrl-C".into(), "Ctrl-Shift-J".into(), "Ctrl-Alt-Shift-F2".into(), "Ctrl-U".into()];
    let hint = "Enter replace · Insert add · Del clear · Shift+Del restore";
    let row = ShortcutLayout::new(240.0, 1.0, bindings.clone(), hint, |s| s.len() as f32 * 7.0);
    assert_eq!(row.chips.iter().map(|(lines, _)| lines.join(" ")).collect::<Vec<_>>(), bindings);
    assert!(row.chips.windows(2).any(|chips| chips[1].1.y > chips[0].1.y));
    assert!(row.chips.iter().all(|(_, r)| r.right() <= 240.0 && r.bottom() < row.hint_top));
    assert_eq!(row.hint_lines.join(" "), hint);
    assert!(row.height > row.hint_top + 16.0);
}

#[test]
fn shortcut_editing_keys_work_when_assigned_and_ignore_captured_text() {
    let mut a = app();
    let mut config = a.config().clone();
    config.hotkeys.insert("new-window".into(), vec!["Insert".into()]);
    a.set_config(config);
    select_shortcut(&mut a, "new tab");
    key(&mut a, Key::Insert);
    key(&mut a, Key::Space);
    a.on_event(Event::Char(' '));
    assert_eq!(a.settings.as_ref().unwrap().query, "new tab");
    key(&mut a, Key::Enter);
    assert_eq!(a.shortcut_text(Action::NewTab), "Ctrl-Shift-T, Space");
}

#[test]
fn font_suggestions_filter_by_family_and_accept_keyboard_or_click() {
    let mut a = app();
    a.chrome = a.tab_chrome();
    let mono: Vec<_> = ["Cascadia Code", "Cascadia Mono PL"].map(str::to_owned).into();
    let mut all = mono.clone();
    all.push("Book Caslon".into());
    a.set_font_families(mono, all);
    a.run(Action::Settings);
    a.show_settings_page(PAGES.iter().position(|p| *p == APPEARANCE).unwrap());
    key(&mut a, Key::Enter);
    typed(&mut a, "CAS");
    assert_eq!(a.settings.as_ref().unwrap().font_matches, ["Cascadia Code", "Cascadia Mono PL"]);
    key(&mut a, Key::Down);
    key(&mut a, Key::Enter);
    assert_eq!(saved(&mut a).unwrap().terminal.font, "Cascadia Mono PL");
    typed(&mut a, "interface font");
    key(&mut a, Key::Enter);
    typed(&mut a, "casl");
    let r = a.settings_geometry().unwrap().suggestions[0].1;
    a.settings_click(r.x + 2.0, r.y + 2.0);
    assert_eq!(saved(&mut a).unwrap().appearance.ui_font, "Book Caslon");
    key(&mut a, Key::Enter);
    typed(&mut a, "custom family");
    key(&mut a, Key::Enter);
    assert_eq!(a.config().appearance.ui_font, "custom family");
}

#[test]
fn font_suggestions_limit_matches_and_keep_the_last_choice_visible() {
    let mut a = app();
    a.set_viewport(520, 290, 1.0);
    a.chrome = a.tab_chrome();
    let mono = (0..13).map(|i| format!("Example Mono {i}")).collect();
    a.set_font_families(mono, Vec::new());
    a.run(Action::Settings);
    typed(&mut a, "terminal.fallback-font");
    key(&mut a, Key::Enter);
    typed(&mut a, "EXample");
    for _ in 0..10 {
        key(&mut a, Key::Down);
    }
    let page = a.settings.as_ref().unwrap();
    assert_eq!((page.font_matches.len(), page.font_index), (8, 7));
    let geo = a.settings_geometry().unwrap();
    let &(index, last) = geo.suggestions.last().unwrap();
    assert_eq!(index, 7);
    assert!(last.bottom() <= geo.list.bottom());
    a.settings_click(last.x + 1.0, last.y + 1.0);
    assert_eq!(saved(&mut a).unwrap().terminal.fallback_font, "Example Mono 7");
}

#[test]
fn setting_keys_are_unique() {
    let mut keys: Vec<_> = SETTINGS.iter().map(|s| s.key).collect();
    keys.sort();
    keys.dedup();
    assert_eq!(keys.len(), SETTINGS.len());
}

#[test]
fn config_page_reports_disk_status_and_runs_file_actions() {
    let mut a = app();
    a.set_config_path(Some("data/config.toml".to_owned()));
    a.run(Action::Settings);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::CheckConfigFile)));
    a.on_event(ctrl(Key::PageUp));
    let page = a.settings.as_ref().unwrap();
    assert_eq!(PAGES[page.page], "Config file");
    let rows: Vec<_> = page.shown.iter().map(|&i| &SETTINGS[i]).collect();
    assert_eq!(rows.iter().map(|s| s.label).collect::<Vec<_>>(), ["File path", "Open in the editor", "Open the folder", "File status", "Show the defaults"]);
    assert_eq!(a.setting_text(rows[0]), "data/config.toml");
    key(&mut a, Key::Enter);
    assert!(!a.settings.as_ref().unwrap().editing());
    a.set_config_status(ConfigStatus::Valid);
    assert_eq!(a.setting_text(rows[3]), t("The config file is valid"));
    a.set_config_status(ConfigStatus::Unreadable("line 3, column 9: invalid key".into()));
    assert_eq!(a.setting_text(rows[3]), "line 3, column 9: invalid key");
    for (at, expected) in [(1, Action::OpenConfigFile), (2, Action::OpenConfigFolder), (4, Action::ShowDefaultConfig)] {
        assert!(matches!(rows[at].control, Control::Run { action, .. } if action == &expected));
        a.settings.as_mut().unwrap().selected = at;
        key(&mut a, Key::Enter);
        assert!(a.take_effects().iter().any(|e| matches!((e, &expected),
            (Effect::OpenConfigFile, Action::OpenConfigFile) | (Effect::OpenConfigFolder, Action::OpenConfigFolder) | (Effect::ShowDefaultConfig, Action::ShowDefaultConfig))));
    }
}

#[test]
fn application_page_opens_the_notes_and_checks_for_updates_in_place() {
    let mut a = app();
    a.chrome = a.tab_chrome();
    a.run(Action::Settings);
    let page = a.settings.as_ref().unwrap();
    let keys: Vec<_> = page.shown.iter().map(|&i| SETTINGS[i].key).collect();
    assert_eq!(keys[..4], APPLICATION_ACTIONS);
    assert_eq!(keys[4], "appearance.language");
    assert!(!keys.contains(&"appearance.animations"));
    let geo = a.settings_geometry().unwrap();
    let about = geo.about.unwrap();
    let link = |n| geo.rows.iter().find(|row| row.kind == RowKind::Item(n)).unwrap().control;
    assert!(link(0).x >= about.x && link(0).right() <= about.right());
    assert!(link(1).x >= about.right());
    assert!(geo.rows.iter().any(|row| row.kind == RowKind::Section(APPLICATION_SETTINGS)));
    for (n, prefix) in [(1, "https://github.com/brano-san/Aster/issues/new?body="), (2, "https://github.com/brano-san/Aster")] {
        let r = link(n);
        a.settings_click(r.x + 8.0, r.y + 8.0);
        let effects = a.take_effects();
        assert!(effects.iter().any(|e| matches!(e, Effect::Open(target) if if n == 1 { target.starts_with(prefix) } else { target == prefix })));
    }
    let r = link(3);
    a.settings_click(r.x + 8.0, r.y + 8.0);
    let url = concat!("https://github.com/brano-san/Aster/releases/tag/v", env!("CARGO_PKG_VERSION"));
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Open(target) if target == url)));
    a.settings.as_mut().unwrap().selected = 0;
    key(&mut a, Key::Enter);
    let effects = a.take_effects();
    assert!(effects.iter().any(|e| matches!(e, Effect::Update(crate::update::UpdateRequest::Check { manual: true }))));
    assert!(!effects.iter().any(|e| matches!(e, Effect::Open(_))));
    key(&mut a, Key::Enter);
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::Update(_))));
    a.settings.as_mut().unwrap().selected = keys.iter().position(|&key| key == "updates.check-automatically").unwrap();
    key(&mut a, Key::Enter);
    key(&mut a, Key::Home);
    key(&mut a, Key::Enter);
    assert!(!saved(&mut a).unwrap().updates.check_automatically);

    use crate::update::{Release, UpdateEvent, UpdateRequest};
    let release = Release { version: "9.1.0".into(), notes: String::new(), url: String::new(), signature: String::new() };
    a.on_update(UpdateEvent::Checked { manual: true, found: Ok(Some(release.clone())) });
    assert_eq!(a.application_update_label(), t("Update"));
    a.settings.as_mut().unwrap().selected = 0;
    key(&mut a, Key::Enter);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Update(UpdateRequest::Install(target)) if *target == release)));
    assert_eq!(a.application_update_label(), t("Downloading…"));
}

#[test]
fn application_overview_stacks_on_narrow_windows_and_leaves_room_for_search_results() {
    let mut page = SettingsPage::new();
    let viewport = Rect::new(0.0, 0.0, 500.0, 600.0);
    let geo = geometry(viewport, 1.0, &page);
    let about = geo.about.unwrap();
    assert_eq!(about.w, geo.list.w);
    for row in &geo.rows[1..APPLICATION_ACTIONS.len()] {
        assert!(row.rect.y >= about.bottom());
        assert_eq!(row.rect.w, about.w);
    }
    page.query = "github".into();
    page.refilter();
    let searched = geometry(viewport, 1.0, &page);
    assert!(searched.about.is_none());
    assert!(page.shown.iter().any(|&i| SETTINGS.get(i).is_some_and(|setting| setting.key == "action.open-repository")));
}

#[test]
fn autostart_is_off_by_default_and_can_be_toggled_from_application_settings() {
    let mut a = app();
    assert!(!a.config().system.autostart);
    a.run(Action::Settings);
    let page = a.settings.as_mut().unwrap();
    page.selected = page.shown.iter().position(|&i| SETTINGS[i].key == "system.autostart").unwrap();
    key(&mut a, Key::Enter);
    key(&mut a, Key::End);
    key(&mut a, Key::Enter);
    assert!(saved(&mut a).unwrap().system.autostart);
}

#[test]
fn applications_menu_shows_only_the_available_launcher_action() {
    let mut a = app();
    a.run(Action::Settings);
    a.settings.as_mut().unwrap().os = Os::Linux;
    let launcher_action = |app: &App| app.settings.as_ref().unwrap().shown.iter().position(|&i| {
        matches!(SETTINGS[i].control, Control::Run { action: Action::ApplicationsMenu(_), .. })
    });
    assert!(launcher_action(&a).is_none());
    for installed in [false, true] {
        a.set_launcher_installed(installed);
        a.settings.as_mut().unwrap().selected = launcher_action(&a).unwrap();
        key(&mut a, Key::Enter);
        assert!(a.take_effects().iter().any(|e| matches!(e, Effect::ApplicationsMenu(install) if *install != installed)));
    }
}

#[test]
fn values_are_written_by_path_and_type_checked() {
    let config = set(&Config::default(), "terminal.search-options.regex", Value::Boolean(true)).unwrap();
    assert!(config.terminal.search_options.regex);
    let config = set(&config, "appearance.dock", Value::String("left".into())).unwrap();
    assert_eq!(config.appearance.dock, crate::config::Dock::Left);
    assert!(set(&config, "appearance.dock", Value::String("middle".into())).is_err());
    assert!(set(&config, "terminal.font-size", Value::String("big".into())).is_err());
}

#[test]
fn numbers_print_without_float_noise() {
    assert_eq!(number_text(14.0), "14");
    assert_eq!(number_text(0.550000011920929), "0.55");
}

#[test]
fn settings_search_ranks_exact_prefix_word_hint_and_key_before_section_matches() {
    let query = "font";
    for (index, (label, hint, key)) in [("Font", "", "a"), ("Font size", "", "b"), ("Fallback font", "", "c"), ("Spacing", "Terminal font spacing", "d"), ("Family", "", "terminal.font"), ("Other", "", "e")].into_iter().enumerate() {
        assert_eq!(usize::from(match_rank(query, &[label], &[hint], key)), index);
    }
    assert_eq!(match_rank("шрифт", &["Font", "Шрифт"], &[], ""), 0);
    let mut page = SettingsPage::new();
    page.query = query.into();
    page.refilter();
    let ranks: Vec<_> = page.shown.iter().map(|&i| page.result_rank(i, query).unwrap()).collect();
    assert!(ranks.len() >= 3 && ranks.windows(2).all(|pair| pair[0] <= pair[1]));
}

#[test]
fn the_query_filters_by_every_word_across_label_hint_and_section() {
    let mut page = SettingsPage::new();
    page.vault.configured = true;
    page.installation = crate::installation::State::Available;
    let mut listed = std::collections::BTreeSet::new();
    use crate::default_terminal::State as DefaultTerminal;
    use crate::sync::Backend;
    for (installed, backend, terminal) in [
        (None, Backend::Off, DefaultTerminal::Unavailable),
        (Some(false), Backend::Folder, DefaultTerminal::Available),
        (Some(true), Backend::Git, DefaultTerminal::Selected),
        (None, Backend::Https, DefaultTerminal::Unavailable),
    ] {
        page.launcher_installed = installed;
        page.sync.backend = backend;
        page.default_terminal = terminal;
        page.profiles_advanced = false;
        for (k, name) in PAGES.iter().enumerate() {
            page.show_page(k);
            assert!(page.shown.iter().all(|&i| page.section(i) == *name), "{name} shows only its own items");
            listed.extend(page.shown.iter().copied().filter(|&i| i < SETTINGS.len()));
            if *name == PROFILES {
                page.profiles_advanced = true;
                page.refilter();
                listed.extend(page.shown.iter().copied().filter(|&i| i < SETTINGS.len()));
            }
            if *name == SHORTCUTS {
                assert!(page.shown.iter().any(|&i| shortcut(i).is_some()), "shortcuts have their page");
            }
        }
    }
    let supported = |s: &Setting| s.supported(page.os, cfg!(windows));
    let tab_settings: Vec<_> = SETTINGS.iter().enumerate().filter(|(i, s)| supported(s) && !listed.contains(i)).map(|(_, setting)| setting.key).collect();
    let count = SETTINGS.iter().filter(|s| supported(s)).count();
    assert_eq!(tab_settings, ["extensions.index-url", "appearance.color-scheme", "appearance.light-color-scheme"]);
    for key in tab_settings {
        page.show_page(0);
        page.query = key.into();
        page.refilter();
        let index = SETTINGS.iter().position(|setting| setting.key == key).unwrap();
        assert!(page.shown.contains(&index), "{key} is reachable via settings search");
        listed.insert(index);
    }
    assert_eq!(listed.len(), count, "every supported setting is on some page");
    page.query = "dock top".into();
    page.refilter();
    let keys: Vec<_> = page.shown.iter().map(|&i| SETTINGS[i].key).collect();
    assert_eq!(keys, ["appearance.dock-always-on-top"]);
}

#[cfg(windows)]
#[test]
fn install_action_is_visible_only_for_an_unpacked_nonportable_copy() {
    use crate::installation::State;
    let setting = SETTINGS.iter().position(|setting| setting.key == "action.install-for-user").unwrap();
    let mut page = SettingsPage::new();
    for state in [State::Unavailable, State::Installed, State::Available] {
        page.installation = state;
        page.refilter();
        assert_eq!(page.shown.contains(&setting), state == State::Available);
    }
}

#[test]
fn boolean_options_switch_with_one_key_press() {
    let mut a = app();
    a.run(Action::Settings);
    typed(&mut a, "blinking");
    assert!(a.config().terminal.cursor_blink);
    key(&mut a, Key::Enter);
    assert!(!a.config().terminal.cursor_blink);
    assert!(a.settings.as_ref().unwrap().choice_menu.is_none());
    assert_eq!(saved(&mut a).map(|c| c.terminal.cursor_blink), Some(false));
    key(&mut a, Key::Right);
    assert!(a.config().terminal.cursor_blink);
    key(&mut a, Key::Left);
    assert!(!a.config().terminal.cursor_blink);
    key(&mut a, Key::Enter);
    assert!(a.config().terminal.cursor_blink);
    key(&mut a, Key::Escape);
    assert!(a.settings_open(), "the first escape clears the query");
    key(&mut a, Key::Escape);
    assert!(!a.settings_open());
}

#[test]
fn arrows_step_numbers_within_bounds_and_cycle_choices() {
    let mut a = app();
    a.run(Action::Settings);
    typed(&mut a, "font size");
    key(&mut a, Key::Right);
    assert_eq!(a.config().terminal.font_size, 15.0);
    for _ in 0..60 {
        key(&mut a, Key::Right);
    }
    assert_eq!(a.config().terminal.font_size, 48.0);
    a.settings = Some(SettingsPage::new());
    typed(&mut a, "cursor shape");
    key(&mut a, Key::Left);
    assert_eq!(a.config().terminal.cursor, crate::config::CursorStyle::Underline);
    key(&mut a, Key::Right);
    assert_eq!(a.config().terminal.cursor, crate::config::CursorStyle::Block);
}

#[test]
fn integer_settings_stay_integers() {
    let mut a = app();
    a.run(Action::Settings);
    typed(&mut a, "scrollback");
    key(&mut a, Key::Right);
    assert_eq!(a.config().terminal.scrollback_lines, 26_000);
    assert!(saved(&mut a).is_some());
}

#[test]
fn text_and_numbers_are_edited_in_place() {
    let mut a = app();
    a.run(Action::Settings);
    typed(&mut a, "interface font");
    key(&mut a, Key::Enter);
    typed(&mut a, "Inter");
    key(&mut a, Key::Enter);
    assert_eq!(a.config().appearance.ui_font, "Inter");
    a.settings = Some(SettingsPage::new());
    typed(&mut a, "line padding");
    key(&mut a, Key::Enter);
    key(&mut a, Key::Backspace);
    typed(&mut a, "7");
    key(&mut a, Key::Escape);
    assert_eq!(a.config().terminal.line_padding, 0.0, "escape drops the edit");
    key(&mut a, Key::Enter);
    key(&mut a, Key::Backspace);
    typed(&mut a, "99");
    key(&mut a, Key::Enter);
    assert_eq!(a.config().terminal.line_padding, 20.0, "typed numbers are clamped");
}

#[test]
fn the_default_profile_offers_the_automatic_choice_and_every_profile() {
    let mut a = app();
    a.run(Action::Settings);
    typed(&mut a, "default profile");
    key(&mut a, Key::Right);
    assert_eq!(a.config().terminal.profile, "local:a");
    key(&mut a, Key::Right);
    key(&mut a, Key::Right);
    assert_eq!(a.config().terminal.profile, "");
}

#[test]
fn keys_do_not_reach_the_terminal_while_settings_are_open() {
    let mut a = app();
    a.open_default_tab();
    a.run(Action::Settings);
    typed(&mut a, "ls");
    key(&mut a, Key::Enter);
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::Write { .. })));
}

#[test]
fn the_settings_scrollbar_drags_and_jumps_on_click() {
    use crate::input::MouseButton;

    let mut a = app();
    a.set_viewport(1000, 360, 1.0);
    a.chrome = a.tab_chrome();
    a.run(Action::Settings);
    let geo = a.settings_geometry().unwrap();
    let max = geo.height - geo.list.h;
    assert!(max > 0.0);
    let x = geo.list.right() + 10.0;
    let top = geo.list.y + 8.0;
    let bottom = geo.list.bottom() + 10.0;
    let down = |a: &mut App, y| a.on_event(Event::MouseDown { x, y, button: MouseButton::Left, clicks: 1 });
    let up = |a: &mut App, y| a.on_event(Event::MouseUp { x, y, button: MouseButton::Left });

    down(&mut a, top);
    assert_eq!(a.settings.as_ref().unwrap().scroll, 0.0);
    a.on_event(Event::MouseMove { x, y: bottom });
    assert_eq!(a.settings.as_ref().unwrap().scroll, max);
    up(&mut a, bottom);
    a.on_event(Event::MouseMove { x, y: top });
    assert_eq!(a.settings.as_ref().unwrap().scroll, max);
    down(&mut a, top);
    up(&mut a, top);
    assert_eq!(a.settings.as_ref().unwrap().scroll, 0.0);
}

#[test]
fn moving_the_selection_scrolls_it_into_view() {
    let mut a = app();
    a.set_viewport(1000, 360, 1.0);
    a.chrome = a.tab_chrome();
    a.run(Action::Settings);
    let rows = a.settings.as_ref().unwrap().shown.len();
    for _ in 0..rows {
        key(&mut a, Key::Down);
    }
    let geo = a.settings_geometry().unwrap();
    let page = a.settings.as_ref().unwrap();
    assert_eq!(page.selected, rows - 1);
    let row = geo.rows.iter().find(|r| r.kind == RowKind::Item(page.selected)).unwrap();
    assert!(row.rect.bottom() <= geo.list.bottom() + 0.5 && row.rect.y >= geo.list.y);
    assert!(page.scroll > 0.0);
}

#[test]
fn clicking_a_boolean_switch_or_its_card_flips_it_once() {
    let mut a = app();
    a.chrome = a.tab_chrome();
    a.run(Action::Settings);
    typed(&mut a, "copy on select");
    let row = a.settings_geometry().unwrap().rows.into_iter().find(|r| matches!(r.kind, RowKind::Item(_))).unwrap();
    assert!(a.config().terminal.copy_on_select);
    a.settings_click(row.control.right() - 10.0, row.control.y + 10.0);
    assert!(!a.config().terminal.copy_on_select);
    assert!(a.settings_geometry().unwrap().suggestions.is_empty());
    a.on_event(Event::MouseUp { button: crate::input::MouseButton::Left, x: row.control.right() - 10.0, y: row.control.y + 10.0 });
    a.settings_click(row.rect.x + 30.0, row.rect.y + row.rect.h / 2.0);
    assert!(a.config().terminal.copy_on_select);
}

#[test]
fn action_cards_run_when_clicked_anywhere_and_only_once() {
    let mut a = app();
    a.chrome = a.tab_chrome();
    a.run(Action::Settings);
    typed(&mut a, "action.open-log");
    a.take_effects();
    let row = a.settings_geometry().unwrap().rows.into_iter().find(|r| matches!(r.kind, RowKind::Item(_))).unwrap();
    a.settings_click(row.rect.x + 30.0, row.rect.y + row.rect.h / 2.0);
    let opened = a.take_effects().iter().filter(|e| matches!(e, Effect::OpenLog)).count();
    assert_eq!(opened, 1);
    a.on_event(Event::MouseUp { button: crate::input::MouseButton::Left, x: row.rect.x + 30.0, y: row.rect.y + row.rect.h / 2.0 });
    a.settings_click(row.control.x + 10.0, row.control.y + 10.0);
    let opened = a.take_effects().iter().filter(|e| matches!(e, Effect::OpenLog)).count();
    assert_eq!(opened, 1);
}

#[test]
fn every_setting_has_an_icon_and_controls_share_one_width() {
    for setting in SETTINGS {
        assert!(!crate::settings::setting_icon(setting).is_empty(), "{}", setting.key);
        let width = control_width(setting.control);
        match setting.control {
            Control::Toggle => assert_eq!(width, super::geometry::TOGGLE_WIDTH),
            Control::ReadOnly(_) => assert_eq!(width, 0.0),
            _ => assert_eq!(width, crate::settings::CONTROL_WIDTH, "{}", setting.key),
        }
    }
}

#[test]
fn long_descriptions_grow_the_card_instead_of_overflowing() {
    let mut page = SettingsPage::new();
    page.show_page(PAGES.iter().position(|&page| page == SYSTEM).unwrap());
    let content = Rect::new(0.0, 0.0, 1000.0, 2000.0);
    let item = page.shown[page.shown.len() - 1];
    let before = geometry(content, 1.0, &page);
    let height = |geo: &SettingsGeometry| geo.rows.iter().find(|r| matches!(r.kind, RowKind::Item(n) if page.shown[n] == item)).unwrap().rect.h;
    page.hint_rows.insert(item, vec!["one".into(), "two".into(), "three".into()]);
    let after = geometry(content, 1.0, &page);
    assert!(height(&after) > height(&before));
    assert!(height(&before) >= 64.0);
}

#[test]
fn each_section_is_listed_in_one_piece() {
    let mut seen: Vec<&str> = Vec::new();
    for s in SETTINGS {
        if seen.last() != Some(&s.section) {
            assert!(!seen.contains(&s.section), "{} appears in two places", s.section);
            seen.push(s.section);
        }
    }
}

fn ctrl_shift(c: char) -> Mods {
    let _ = c;
    Mods { ctrl: true, shift: true, ..Mods::NONE }
}

fn select_shortcut(a: &mut App, query: &str) {
    a.run(Action::Settings);
    typed(a, query);
    let page = a.settings.as_ref().unwrap();
    let at = page.shown.iter().position(|&i| shortcut(i).is_some()).expect("a shortcut row");
    a.settings.as_mut().unwrap().selected = at;
}

#[test]
fn table_names_refresh_shortcuts_in_live_and_stashed_settings() {
    let mut a = crate::support::ready(Config::default());
    a.run(Action::Settings);
    a.show_settings_page(PAGES.iter().position(|&page| page == SHORTCUTS).unwrap());
    let mut config = a.config().clone();
    config.key_tables.insert("second".into(), Default::default());
    a.set_config(config.clone());
    let page = a.settings.as_mut().unwrap();
    page.query = "profiles activate-key-table".into();
    page.refilter();
    assert!(page.shown.is_empty());
    page.query = "activate-key-table".into();
    page.refilter();
    let second = Action::ActivateKeyTable("second".into());
    assert_eq!(page.current_shortcut(), Some(second.clone()));
    assert_eq!(page.section(page.current_item().unwrap()), SHORTCUTS);
    page.capture = Some(Capture::new(second.clone(), Target::Add));
    config.key_tables.insert("first".into(), Default::default());
    a.set_config(config.clone());
    assert_eq!(a.settings.as_ref().unwrap().current_shortcut(), Some(second.clone()));
    a.activate(0);
    a.track_tab();
    config.key_tables.remove("second");
    config.key_tables.insert("third".into(), Default::default());
    a.set_config(config.clone());
    let page = a.settings_stash.as_ref().unwrap();
    assert!(page.capture.is_none());
    assert_eq!(page.query, "activate-key-table");
    assert!(page.shown.iter().all(|&item| page.section(item) == SHORTCUTS));
    let actions: Vec<_> = page.shown.iter().filter_map(|&i| page.shortcut(i)).collect();
    assert!(actions.contains(&Action::ActivateKeyTable("third".into())) && !actions.contains(&second));
    config.key_tables.clear();
    a.set_config(config);
    a.activate(1);
    a.track_tab();
    assert!(a.settings.as_ref().unwrap().shown.is_empty());
}

#[test]
fn a_captured_shortcut_replaces_the_binding_and_frees_it_elsewhere() {
    let mut a = app();
    select_shortcut(&mut a, "new tab");
    key(&mut a, Key::Enter);
    assert!(a.settings.as_ref().unwrap().capture.is_some());
    a.on_event(Event::Key { key: Key::Char('P'), mods: ctrl_shift('P'), pressed: true });
    key(&mut a, Key::Enter);
    let config = saved(&mut a).expect("saved");
    assert_eq!(config.hotkeys.get("new-tab"), Some(&vec!["Ctrl-Shift-P".to_owned()]));
    assert_eq!(config.hotkeys.get("command-selector"), Some(&Vec::<String>::new()), "the old owner loses it");
    assert!(a.settings.as_ref().unwrap().notice.as_deref().is_some_and(|n| n.contains("Show command selector")));
    assert_eq!(a.shortcut_text(Action::NewTab), "Ctrl-Shift-P");
}

#[test]
fn escape_cancels_capture_and_delete_clears_or_restores_the_default() {
    let mut a = app();
    select_shortcut(&mut a, "new tab");
    key(&mut a, Key::Enter);
    key(&mut a, Key::Escape);
    assert!(a.settings.as_ref().unwrap().capture.is_none());
    assert!(a.settings_open(), "escape only ends the capture");
    key(&mut a, Key::Delete);
    assert_eq!(a.shortcut_text(Action::NewTab), "None");
    a.on_event(Event::Key { key: Key::Delete, mods: Mods { shift: true, ..Mods::NONE }, pressed: true });
    assert_eq!(a.shortcut_text(Action::NewTab), "Ctrl-Shift-T");
    assert!(!a.config().hotkeys.contains_key("new-tab"));
}

#[test]
fn the_settings_shortcut_itself_can_be_captured() {
    let mut a = app();
    select_shortcut(&mut a, "open settings");
    key(&mut a, Key::Enter);
    a.on_event(Event::Key { key: Key::Char(','), mods: Mods { ctrl: true, ..Mods::NONE }, pressed: true });
    assert!(a.settings_open());
    assert_eq!(a.shortcut_text(Action::Settings), "Ctrl-,");
}

fn select_profile(a: &mut App, name: &str) {
    a.run(Action::Settings);
    if a.settings.as_ref().unwrap().profiles.iter().any(|p| p.name == name && p.hidden) {
        a.settings.as_mut().unwrap().show_hidden_profiles = true;
    }
    a.settings.as_mut().unwrap().show_page(PAGES.iter().position(|p| *p == PROFILES).unwrap());
    let page = a.settings.as_ref().unwrap();
    let at = page.shown.iter().position(|&i| match page.profile_at(i) {
        Some(p) => p.name == name,
        None => name.is_empty() && page.is_new_profile(i),
    }).expect("a profile row");
    a.settings.as_mut().unwrap().selected = at;
}

fn ctrl(k: Key) -> Event {
    Event::Key { key: k, mods: Mods { ctrl: true, ..Mods::NONE }, pressed: true }
}

fn focus_field(a: &mut App, tab: &str, label: &str) {
    let editor = a.settings.as_ref().unwrap().editor.as_ref().unwrap();
    let index = editor.tabs.iter().position(|t| t.label == tab).expect("editor tab");
    let steps = (index + editor.tabs.len() - editor.tab) % editor.tabs.len();
    for _ in 0..steps { a.on_event(ctrl(Key::Tab)); }
    let editor = a.settings.as_ref().unwrap().editor.as_ref().unwrap();
    let fields = &editor.tabs[editor.tab].fields;
    let index = fields.iter().position(|f| f.label == label).expect("editor field");
    let steps = (index + fields.len() - editor.focus) % fields.len();
    for _ in 0..steps { key(a, Key::Tab); }
}

fn choose_template(a: &mut App, name: &str) {
    select_profile(a, "");
    key(a, Key::Enter);
    key(a, Key::Enter);
    typed(a, name);
    key(a, Key::Enter);
}

#[test]
fn profile_choices_commit_only_after_accepting_the_highlighted_option() {
    let mut a = app();
    let mut config = a.config().clone();
    config.groups.extend(["Build", "Prod", "Test"].map(|name| crate::profile::ProfileGroup { name: name.into(), ..Default::default() }));
    a.set_config(config);
    choose_template(&mut a, "Local shell");
    focus_field(&mut a, "General", "Name");
    typed(&mut a, "Terminal");
    focus_field(&mut a, "General", "Group");

    key(&mut a, Key::Enter);
    key(&mut a, Key::End);
    let editor = a.settings.as_ref().unwrap().editor.as_ref().unwrap();
    assert!(editor.tabs[editor.tab].fields[editor.focus].value.is_empty());
    key(&mut a, Key::Escape);

    key(&mut a, Key::Space);
    key(&mut a, Key::End);
    key(&mut a, Key::Up);
    key(&mut a, Key::Enter);
    a.on_event(ctrl(Key::Enter));
    assert_eq!(saved(&mut a).unwrap().profiles[0].group.as_deref(), Some("Prod"));
}

#[test]
fn profile_on_off_fields_use_the_same_dropdown_as_other_choices() {
    let mut a = app();
    choose_template(&mut a, "Local shell");
    focus_field(&mut a, "General", "Name");
    typed(&mut a, "Private");
    focus_field(&mut a, "General", "Hidden");
    key(&mut a, Key::Enter);
    let editor = a.settings.as_ref().unwrap().editor.as_ref().unwrap();
    assert_eq!(editor.tabs[editor.tab].fields[editor.focus].value, "false");
    key(&mut a, Key::End);
    key(&mut a, Key::Enter);
    a.on_event(ctrl(Key::Enter));
    assert!(saved(&mut a).unwrap().profiles[0].hidden);
}

#[test]
fn an_editable_profile_choice_keeps_text_entry_and_accepts_a_mouse_selection() {
    use crate::profiles_page::layout::field_control;
    let mut a = app();
    choose_template(&mut a, "Serial port");
    typed(&mut a, "COM42");
    focus_field(&mut a, "Serial", "Speed");
    a.chrome = a.tab_chrome();
    let area = a.settings_geometry().unwrap().page;
    let page = a.settings.as_ref().unwrap();
    let layout = page.profile_layout(area, 1.0).unwrap();
    let editor = page.editor.as_ref().unwrap();
    let slot = layout.fields.iter().find(|(i, _)| *i == editor.focus).unwrap().1;
    let field = field_control(slot, 1.0);
    a.settings_click(field.x + 12.0, field.y + 10.0);
    typed(&mut a, "12345");
    assert!(a.settings.as_ref().unwrap().profile_choice().is_none());

    a.settings_click(field.right() - 12.0, field.y + 10.0);
    let page = a.settings.as_ref().unwrap();
    let editor = page.editor.as_ref().unwrap();
    assert_eq!(editor.tabs[editor.tab].fields[editor.focus].value, "12345");
    let (focus, open) = page.profile_choice().unwrap();
    let (_, row) = layout.choice_rows(1.0, focus, open).into_iter().find(|(i, _)| open.options[*i].0 == "?").unwrap();
    a.settings_click(row.x + 12.0, row.y + 10.0);
    a.on_event(ctrl(Key::Enter));
    assert_eq!(saved(&mut a).unwrap().profiles[0].serial.as_deref(), Some("COM42:?"));
}

#[test]
fn new_profile_templates_prefill_the_editor_and_focus_the_connection_field() {
    let mut a = app();
    for (name, tab, initial) in [("Local shell", "Command", "a.exe"), ("SSH connection", "SSH", ""), ("Serial port", "Serial", ""), ("Telnet", "Network", "telnet://"), ("TCP", "Network", "tcp://")] {
        choose_template(&mut a, name);
        let editor = a.settings.as_ref().unwrap().editor.as_ref().unwrap();
        let active = &editor.tabs[editor.tab];
        assert_eq!((editor.focus, active.label.as_str(), active.fields[editor.focus].value.as_str()), (0, tab, initial));
        assert!(editor.tabs[0].fields[0].value.is_empty());
        if tab != "Command" { assert!(editor.tabs.iter().all(|t| t.label != "Command")); }
        key(&mut a, Key::Escape);
    }
    select_profile(&mut a, "");
    key(&mut a, Key::Enter);
    key(&mut a, Key::Escape);
    let page = a.settings.as_ref().unwrap();
    assert!(page.is_new_profile(page.current_item().unwrap()));
    assert!(page.editor.is_none() && a.overlay.is_none() && saved(&mut a).is_none());
}

#[test]
fn h_toggles_custom_and_detected_profiles_preserving_selection_and_query() {
    let mut a = app();
    let mut config = a.config().clone();
    config.profiles.push(Profile { id: "custom:mine".into(), name: "Mine".into(), command: "shell".into(), ..Default::default() });
    a.set_config(config);
    for name in ["Alpha", "Mine"] {
        select_profile(&mut a, name);
        for hidden in [true, false] {
            key(&mut a, Key::Char('H'));
            typed(&mut a, "h");
            let page = a.settings.as_ref().unwrap();
            let row = page.profile_at(page.current_item().unwrap()).unwrap();
            assert_eq!((row.name.as_str(), row.hidden, page.query.as_str()), (name, hidden, ""));
            let id = row.id.clone();
            let config = saved(&mut a).unwrap();
            assert_eq!(config.hidden_profiles.contains(&id), hidden && name == "Alpha");
            assert_eq!(config.profiles[0].hidden, hidden && name == "Mine");
            assert_eq!(a.find_profile(name).unwrap().id, id);
        }
    }
    let mut external = a.config().clone();
    external.hidden_profiles.push("local:b".into());
    a.set_config(external);
    assert!(a.settings.as_ref().unwrap().profiles.iter().any(|row| row.name == "Beta" && row.hidden));
}

#[test]
fn editing_a_layout_preserves_its_tree_and_config_only_fields() {
    let mut a = app();
    let original = Profile {
        id: "custom:pair".into(), name: "Pair".into(), hidden: true,
        on_exit: crate::profile::OnExit::Keep,
        layout: Some(crate::session::ProfileLayout::Split { options: Default::default(), expanded: None,
            vertical: false, ratio: 0.4,
            a: Box::new(crate::session::ProfileLayout::Pane { options: Default::default(), profile: "local:a".into(), cwd: Some("work".into()) }),
            b: Box::new(crate::session::ProfileLayout::Pane { options: Default::default(), profile: "local:b".into(), cwd: None }),
        }),
        ..Default::default()
    };
    let mut config = a.config().clone();
    config.profiles.push(original.clone());
    a.set_config(config);
    select_profile(&mut a, "Pair");
    key(&mut a, Key::Enter);
    typed(&mut a, " renamed");
    a.on_event(ctrl(Key::Enter));
    let updated = Profile { name: "Pair renamed".into(), ..original };
    assert_eq!(saved(&mut a).unwrap().profiles, [updated]);
}

#[test]
fn arguments_split_on_spaces_and_respect_quotes() {
    assert_eq!(split_args(r#"-NoLogo -File "C:\My Scripts\a.ps1" ''"#), ["-NoLogo", "-File", r"C:\My Scripts\a.ps1", ""]);
    assert_eq!(join_args(&["-d".into(), "My Distro".into()]), r#"-d "My Distro""#);
    let mixed = [r#"a'b"c"#, "two words", "", r"C:\tail\", r#"it's "a b"\"#].map(str::to_owned);
    assert_eq!(split_args(&join_args(&mixed)), mixed);
}

#[test]
fn a_detected_profile_is_copied_into_an_editable_custom_one() {
    let mut a = app();
    select_profile(&mut a, "Alpha");
    key(&mut a, Key::Enter);
    let editor = a.settings.as_ref().unwrap().editor.clone().expect("editor");
    assert_eq!(editor.tabs[0].fields[0].value, "Alpha (copy)");
    assert_eq!(editor.original, None);
    focus_field(&mut a, "Command", "Command line");
    typed(&mut a, r#" -l "two words""#);
    key(&mut a, Key::Tab);
    typed(&mut a, r"D:\work");
    a.on_event(ctrl(Key::Enter));
    let config = saved(&mut a).expect("saved");
    let custom = config.profiles.iter().find(|p| p.name == "Alpha (copy)").expect("custom profile");
    assert_eq!(custom.id, "custom:alpha-copy");
    assert_eq!(custom.args, ["-l", "two words"]);
    assert_eq!(custom.cwd.as_deref(), Some(r"D:\work"));
    assert_eq!(custom.env.get("MARK").map(String::as_str), Some("1"), "the copy keeps the environment of its source");
    let page = a.settings.as_ref().unwrap();
    assert!(page.editor.is_none());
    assert_eq!(page.profile_at(page.shown[page.selected]).map(|p| p.source.is_none()), Some(true));
}

#[test]
fn a_new_ssh_profile_needs_only_a_name_and_a_destination() {
    let mut a = app();
    choose_template(&mut a, "SSH connection");
    focus_field(&mut a, "General", "Name");
    a.on_event(ctrl(Key::Backspace));
    a.on_event(ctrl(Key::Enter));
    assert!(a.settings.as_ref().unwrap().editor.as_ref().unwrap().error.is_some(), "a connection still needs a destination");
    typed(&mut a, "Prod");
    focus_field(&mut a, "SSH", "SSH destination");
    typed(&mut a, "deploy@prod");
    a.on_event(ctrl(Key::Enter));
    let config = saved(&mut a).expect("saved");
    let p = config.profiles.iter().find(|p| p.name == "Prod").unwrap();
    assert_eq!((p.ssh.as_deref(), p.command.as_str(), p.args.as_slice()), (Some("deploy@prod"), "ssh", &["deploy@prod".to_owned()][..]));
    assert!(p.ssh_options.as_ref().and_then(|options| options.user.as_ref()).is_none());
}

#[test]
fn ssh_profile_password_actions_use_the_secret_store_and_do_not_save_config() {
    let mut a = app();
    choose_template(&mut a, "SSH connection");
    focus_field(&mut a, "SSH", "SSH destination");
    typed(&mut a, "host");
    focus_field(&mut a, "SSH", "User");
    typed(&mut a, "ann");
    focus_field(&mut a, "SSH", "Password");
    typed(&mut a, "example-secret");
    let editor = a.settings.as_ref().unwrap().editor.as_ref().unwrap();
    assert!(!format!("{editor:?}").contains("example-secret"));
    assert!(!format!("{:?}", a.accessibility_tree()).contains("example-secret"));
    key(&mut a, Key::Enter);
    let effects = a.take_effects();
    assert!(effects.iter().any(|effect| matches!(effect, Effect::SshPassword { destination, options, value: Some(value), .. }
        if destination == "host" && options.user.as_deref() == Some("ann") && value == "example-secret")));
    assert!(effects.iter().all(|effect| !matches!(effect, Effect::SaveConfig(_))));
    focus_field(&mut a, "SSH", "Forget password");
    key(&mut a, Key::Enter);
    assert!(a.take_effects().iter().any(|effect| matches!(effect, Effect::SshPassword { destination, value: None, .. } if destination == "host")));
}

#[test]
fn ctrl_enter_makes_a_profile_the_default_and_custom_ones_delete_after_a_second_press() {
    let mut a = app();
    select_profile(&mut a, "Beta");
    a.on_event(ctrl(Key::Enter));
    assert_eq!(a.config().terminal.profile, "local:b");
    assert!(a.settings.as_ref().unwrap().profiles.iter().any(|p| p.default && p.name == "Beta"));
    key(&mut a, Key::Delete);
    assert!(a.settings.as_ref().unwrap().notice.as_deref().is_some_and(|n| n.contains("cannot be deleted")));

    choose_template(&mut a, "Local shell");
    focus_field(&mut a, "General", "Name");
    a.on_event(ctrl(Key::Backspace));
    typed(&mut a, "Mine");
    a.on_event(ctrl(Key::Enter));
    saved(&mut a);
    let page = a.settings.as_ref().unwrap();
    assert_eq!(page.profile_at(page.shown[page.selected]).map(|p| p.name.as_str()), Some("Mine"));
    a.on_event(ctrl(Key::Enter));
    key(&mut a, Key::Delete);
    assert!(a.config().profiles.iter().any(|p| p.name == "Mine"), "the first press only asks");
    key(&mut a, Key::Delete);
    assert!(!a.config().profiles.iter().any(|p| p.name == "Mine"));
    assert_eq!(a.config().terminal.profile, "", "deleting the default profile falls back to automatic");
}

#[test]
fn a_serial_profile_needs_only_a_name_and_a_port() {
    let mut a = app();
    choose_template(&mut a, "Serial port");
    typed(&mut a, "COM3");
    focus_field(&mut a, "Serial", "Speed");
    typed(&mut a, "9600");
    focus_field(&mut a, "Serial", "Data bits");
    key(&mut a, Key::Left);
    focus_field(&mut a, "Serial", "Parity");
    key(&mut a, Key::Right);
    focus_field(&mut a, "Serial", "Stop bits");
    key(&mut a, Key::Right);
    a.on_event(ctrl(Key::Enter));
    let config = saved(&mut a).expect("saved");
    let p = config.profiles.iter().find(|p| p.name == "COM3").unwrap();
    assert_eq!(p.serial.as_deref(), Some("COM3:9600,8N1"));
    assert!(a.settings.as_ref().unwrap().profiles.iter().any(|r| r.detail == "serial COM3:9600,8N1"));
}

#[test]
fn switching_the_language_setting_translates_the_interface_at_once() {
    let mut a = app();
    a.run(Action::Settings);
    typed(&mut a, "language");
    key(&mut a, Key::Right);
    assert_eq!(a.config().appearance.language, "en");
    assert_eq!(saved(&mut a).map(|c| c.appearance.language), Some("en".to_owned()));
    key(&mut a, Key::Right);
    assert_eq!(a.config().appearance.language, "ru");
    assert_eq!(crate::i18n::language(), "ru");
    let setting = a.settings.as_ref().unwrap().current().unwrap();
    assert_eq!(a.setting_text(setting), "Русский");
    assert_eq!(a.shortcut_text(Action::SplitLeft), "Нет");
    key(&mut a, Key::Right);
    assert_eq!(crate::i18n::language(), "en", "automatic follows the English system language");
    assert_eq!(a.setting_text(setting), "Automatic");
    crate::i18n::set_language("en");
}

#[test]
fn a_network_profile_stores_a_normalized_address() {
    let mut a = app();
    let mut config = a.config().clone();
    config.groups.push(crate::profile::ProfileGroup { name: "Network".into(), ..Default::default() });
    a.set_config(config);
    choose_template(&mut a, "TCP");
    typed(&mut a, "switch");
    a.on_event(ctrl(Key::Enter));
    assert!(a.settings.as_ref().unwrap().editor.as_ref().unwrap().error.is_some(), "TCP needs a port");
    a.on_event(ctrl(Key::Backspace));
    typed(&mut a, "switch.lan");
    focus_field(&mut a, "General", "Group");
    key(&mut a, Key::Right);
    a.on_event(ctrl(Key::Enter));
    let config = saved(&mut a).expect("saved");
    let p = config.profiles.iter().find(|p| p.name == "switch.lan:23").unwrap();
    assert_eq!(p.socket.as_deref(), Some("telnet://switch.lan:23"));
    assert_eq!(p.group.as_deref(), Some("Network"));
    assert!(!p.is_local());
    assert!(a.settings.as_ref().unwrap().profiles.iter().any(|r| r.detail == "telnet://switch.lan:23"));
}

#[test]
fn the_first_letter_typed_after_opening_settings_by_shortcut_is_kept() {
    let mut a = app();
    a.on_event(ctrl(Key::Char(',')));
    assert!(a.settings.is_some());
    a.on_event(Event::Char('n'));
    a.on_event(Event::Char('e'));
    assert_eq!(a.settings.as_ref().unwrap().query, "ne");
    let mut b = app();
    b.on_event(Event::Key { key: Key::Char(','), mods: Mods { ctrl: true, ..Mods::NONE }, pressed: true });
    b.on_event(Event::Char(','));
    b.on_event(Event::Char('\u{1b}'));
    b.on_event(Event::Char('x'));
    assert_eq!(b.settings.as_ref().unwrap().query, "x", "the chord's own character is still swallowed");
}

#[test]
fn the_profile_editor_validates_and_canonicalizes_the_color_scheme() {
    let mut a = app();
    let scheme = a.scheme_names().into_iter().find(|name| *name != name.to_ascii_lowercase()).unwrap();
    choose_template(&mut a, "Local shell");
    focus_field(&mut a, "Colors", "Color scheme");
    typed(&mut a, &scheme.to_ascii_lowercase());
    a.on_event(ctrl(Key::Enter));
    assert_eq!(saved(&mut a).unwrap().profiles[0].scheme.as_deref(), Some(scheme.as_str()));

    key(&mut a, Key::Enter);
    focus_field(&mut a, "Colors", "Color scheme");
    let editor = a.settings.as_ref().unwrap().editor.as_ref().unwrap();
    assert_eq!(editor.tabs[editor.tab].fields[editor.focus].value, scheme);
    a.on_event(ctrl(Key::Backspace));
    typed(&mut a, "unknown scheme");
    a.on_event(ctrl(Key::Enter));
    assert_eq!(a.settings.as_ref().unwrap().editor.as_ref().unwrap().error.as_deref(), Some(t("There is no color scheme with this name")));
    assert!(saved(&mut a).is_none());

    a.on_event(ctrl(Key::Backspace));
    a.on_event(ctrl(Key::Enter));
    assert_eq!(saved(&mut a).unwrap().profiles[0].scheme, None);
}

#[test]
fn color_scheme_page_lists_settings_then_custom_and_builtin_palettes() {
    let mut a = app();
    let mut config = a.config().clone();
    let colors = std::array::from_fn(|i| 0x204060 + i as u32);
    config.color_schemes.push(crate::config::CustomScheme {
        name: "Sample".into(), foreground: "#123456".into(), background: "#abcdef".into(),
        colors: colors.iter().map(|c| format!("#{c:06x}")).collect(), ..Default::default()
    });
    a.set_config(config);
    a.run(Action::Settings);
    a.show_settings_page(PAGES.iter().position(|p| *p == COLORS).unwrap());
    let page = a.settings.as_ref().unwrap();
    assert_eq!(PAGES[page.page], COLORS);
    assert!(page.shown.iter().all(|&i| page.section(i) == COLORS));
    let controls: Vec<_> = page.shown.iter().filter_map(|&i| SETTINGS.get(i)).map(|setting| setting.key).collect();
    assert_eq!(controls, ["appearance.color-scheme-mode", "colors.generate-256", "colors.harmonious"]);
    let rows: Vec<_> = page.shown.iter().filter_map(|&i| page.scheme_at(i)).collect();
    assert_eq!(rows.len(), a.scheme_names().len());
    assert_eq!(*rows[0], SchemeRow { name: "Sample".into(), custom: true, source: None, foreground: 0x123456, background: 0xabcdef, colors });
    assert!(rows[1..].iter().all(|s| !s.custom));
    assert!(rows[1..].windows(2).all(|pair| pair[0].name.to_lowercase() <= pair[1].name.to_lowercase()));
}

#[test]
fn colors_tab_updates_the_other_mode_without_changing_the_active_palette() {
    use crate::settings_colors::SchemeTab;
    let mut a = app();
    a.run(Action::Settings);
    a.show_settings_page(PAGES.iter().position(|&p| p == COLORS).unwrap());
    assert_eq!(a.settings.as_ref().unwrap().scheme_tab, SchemeTab::Dark);
    let bar = a.settings_geometry().unwrap().scheme_bar.unwrap();
    a.settings_click(bar.tabs[1].x + 1.0, bar.tabs[1].y + 1.0);
    assert_eq!(a.settings.as_ref().unwrap().scheme_tab, SchemeTab::Light);
    typed(&mut a, "Dracula");
    let page = a.settings.as_ref().unwrap();
    assert!(page.shown.iter().all(|&i| page.section(i) == COLORS));
    assert_eq!(page.scheme_at(page.current_item().unwrap()).unwrap().name, "Dracula");
    key(&mut a, Key::Enter);
    let config = saved(&mut a).unwrap();
    assert_eq!(config.appearance.light_color_scheme, "Dracula");
    assert_eq!(a.current_scheme(), "Aster Dark");
}

#[test]
fn scheme_references_follow_rename_and_delete_in_rules_and_splits() {
    let mut config = Config::parse("[[tab-rules]]\nhost='first'\nscheme='SAMPLE'\n[[tab-rules]]\nhost='second'\nscheme='sample'\ncolor='#123456'\n[[tab-rules]]\nhost='third'\nscheme='other'").unwrap();
    config.appearance.color_scheme = "Sample".into();
    config.color_schemes.push(crate::config::CustomScheme {
        name: "Sample".into(), foreground: "#123456".into(), background: "#abcdef".into(),
        colors: vec!["#204060".into(); 16], ..Default::default()
    });
    let mut a = crate::support::ready(config.clone());
    let mut b = crate::support::ready(config);
    for window in [&mut a, &mut b] {
        for pane in window.panes.values_mut() {
            pane.profile.scheme = Some("sample".into());
            pane.source_profile.scheme = Some("SAMPLE".into());
        }
    }
    a.run(Action::Settings);
    a.show_settings_page(PAGES.iter().position(|&p| p == COLORS).unwrap());
    key(&mut a, Key::F(2));
    typed(&mut a, "Custom ocean");
    a.on_event(ctrl(Key::Enter));
    for expected in [Some("Custom ocean"), None] {
        if expected.is_none() {
            assert_eq!(crate::settings_colors::removed_rules(a.config(), "Custom ocean"), 1);
            key(&mut a, Key::Delete);
            key(&mut a, Key::Enter);
        }
        let (text, old, new) = a.take_effects().into_iter().find_map(|e| match e {
            Effect::SaveSchemeChange { text, old, new } => Some((text, old, new)),
            _ => None,
        }).unwrap();
        b.replace_pane_scheme(&old, new.as_deref());
        b.set_config(Config::parse(&text).unwrap());
        b.run(Action::SplitRight);
        for window in [&a, &b] {
            let rules = &window.config().tab_rules;
            assert_eq!(rules.len(), if expected.is_some() { 3 } else { 2 });
            assert_eq!(rules[0].scheme.as_deref(), expected);
            assert_eq!(rules[rules.len()-2].color.as_deref(), Some("#123456"));
            assert_eq!(rules.last().unwrap().scheme.as_deref(), Some("other"));
            for pane in window.panes.values() {
                assert_eq!(pane.profile.scheme.as_deref(), expected);
                assert_eq!(pane.source_profile.scheme.as_deref(), expected);
            }
        }
    }
    assert_eq!(b.panes.len(), 3);
}

#[test]
fn deleting_a_custom_scheme_requires_confirmation_and_restores_defaults() {
    let mut a = app();
    let mut config = a.config().clone();
    config.appearance.color_scheme = "Sample".into();
    config.appearance.light_color_scheme = "sample".into();
    config.color_schemes.push(crate::config::CustomScheme {
        name: "Sample".into(), foreground: "#123456".into(), background: "#abcdef".into(),
        colors: vec!["#204060".into(); 16], ..Default::default()
    });
    a.set_config(config);
    a.run(Action::Settings);
    a.show_settings_page(PAGES.iter().position(|&p| p == COLORS).unwrap());
    key(&mut a, Key::Delete);
    assert_eq!(a.settings.as_ref().unwrap().deleting_scheme.as_deref(), Some("Sample"));
    assert!(saved(&mut a).is_none());
    key(&mut a, Key::Escape);
    assert!(a.settings.as_ref().unwrap().deleting_scheme.is_none());
    key(&mut a, Key::Delete);
    key(&mut a, Key::Enter);
    let config = saved(&mut a).unwrap();
    assert!(config.color_schemes.is_empty());
    assert_eq!(config.appearance.color_scheme, "Aster Dark");
    assert_eq!(config.appearance.light_color_scheme, "Aster Light");
    assert!(a.settings.as_ref().unwrap().scheme_item("Sample").is_none());
}

#[test]
fn scheme_controls_respect_future_config_read_only_mode() {
    let mut a = app();
    let mut config = Config::parse("version = 42").unwrap();
    config.appearance.color_scheme = "Sample".into();
    config.color_schemes.push(crate::config::CustomScheme {
        name: "Sample".into(), foreground: "#123456".into(), background: "#abcdef".into(),
        colors: vec!["#204060".into(); 16], ..Default::default()
    });
    a.set_config(config.clone());
    a.run(Action::Settings);
    a.show_settings_page(PAGES.iter().position(|&p| p == COLORS).unwrap());
    a.apply_settings_scheme("Aster Dark".into());
    key(&mut a, Key::Delete);
    key(&mut a, Key::Enter);
    key(&mut a, Key::F(2));
    assert!(a.settings.as_ref().unwrap().scheme_editor.is_some());
    typed(&mut a, "Edited scheme");
    a.on_event(ctrl(Key::Enter));
    assert_eq!(a.config(), &config);
    assert!(saved(&mut a).is_none());
}

#[test]
fn copying_a_builtin_scheme_saves_only_after_validation() {
    let mut a = app();
    a.run(Action::Settings);
    a.show_settings_page(PAGES.iter().position(|&p| p == COLORS).unwrap());
    let bar = a.settings_geometry().unwrap().scheme_bar.unwrap();
    a.settings_click(bar.delete.x + 1.0, bar.delete.y + 1.0);
    let editor = a.settings.as_ref().unwrap().scheme_editor.as_ref().unwrap();
    assert!(editor.original.is_none());
    assert_eq!(editor.fields[0], "Aster Dark (copy)");
    typed(&mut a, "aster light");
    a.on_event(ctrl(Key::Enter));
    assert_eq!(a.settings.as_ref().unwrap().scheme_editor.as_ref().unwrap().error, Some(crate::scheme_editor::SchemeIssue::DuplicateName));
    assert!(saved(&mut a).is_none());
    typed(&mut a, "New scheme");
    key(&mut a, Key::Tab);
    typed(&mut a, "#123456");
    a.on_event(ctrl(Key::Enter));
    let config = saved(&mut a).unwrap();
    assert_eq!(config.appearance.color_scheme, "New scheme");
    assert_eq!(config.color_schemes[0].foreground, "#123456");
    assert!(a.settings.as_ref().unwrap().scheme_editor.is_none());
    key(&mut a, Key::F(2));
    assert_eq!(a.settings.as_ref().unwrap().scheme_editor.as_ref().unwrap().original.as_deref(), Some("New scheme"));
    typed(&mut a, "Discarded");
    key(&mut a, Key::Escape);
    assert_eq!(a.config().color_schemes[0].name, "New scheme");
    assert!(saved(&mut a).is_none());
}

#[test]
fn enter_applies_and_saves_the_selected_color_scheme() {
    let mut a = app();
    a.run(Action::Settings);
    typed(&mut a, "Aster Light");
    let page = a.settings.as_ref().unwrap();
    assert_eq!(page.scheme_at(page.current_item().unwrap()).unwrap().name, "Aster Light");
    assert!(page.current().is_none() && page.current_shortcut().is_none());
    for k in [Key::Left, Key::Right, Key::Delete] {
        key(&mut a, k);
    }
    assert_eq!(a.config().appearance.color_scheme, "Aster Dark");
    assert!(saved(&mut a).is_none());
    key(&mut a, Key::Enter);
    assert_eq!(a.config().appearance.color_scheme, "Aster Light");
    assert_eq!(saved(&mut a).unwrap().appearance.color_scheme, "Aster Light");
}

#[test]
fn partial_scheme_name_is_searchable_from_another_page() {
    let mut a = app();
    a.run(Action::Settings);
    typed(&mut a, "sTeR Li");
    let page = a.settings.as_ref().unwrap();
    assert_eq!(PAGES[page.page], SYSTEM);
    assert!(page.shown.iter().any(|&i| page.scheme_at(i).is_some_and(|s| s.name == "Aster Light")));
}

#[test]
fn opening_color_scheme_page_selects_and_reveals_current_scheme() {
    let mut a = app();
    a.set_viewport(1000, 460, 1.0);
    a.chrome = a.tab_chrome();
    let name = a.scheme_names().pop().unwrap();
    let mut config = a.config().clone();
    config.appearance.color_scheme = name.to_lowercase();
    a.set_config(config);
    a.run(Action::Settings);
    let k = PAGES.iter().position(|&p| p == COLORS).unwrap();
    let r = a.settings_geometry().unwrap().pages[k];
    a.settings_click(r.x + 1.0, r.y + 1.0);
    let assert_current_visible = |a: &App| {
        let page = a.settings.as_ref().unwrap();
        assert_eq!(page.scheme_at(page.current_item().unwrap()).unwrap().name, name);
        let geo = a.settings_geometry().unwrap();
        let row = geo.rows.iter().find(|r| r.kind == RowKind::Item(page.selected)).unwrap();
        assert!(row.rect.y >= geo.list.y && row.rect.bottom() <= geo.list.bottom());
    };
    assert_current_visible(&a);
    a.on_event(ctrl(Key::PageDown));
    a.on_event(ctrl(Key::PageUp));
    assert_current_visible(&a);
}

#[test]
fn clicking_a_scheme_updates_only_the_active_light_mode() {
    let mut a = app();
    a.chrome = a.tab_chrome();
    let mut config = a.config().clone();
    config.appearance.color_scheme_mode = crate::config::SchemeMode::Light;
    let name = a.scheme_names().pop().unwrap();
    a.set_config(config);
    a.run(Action::Settings);
    typed(&mut a, &name);
    let page = a.settings.as_ref().unwrap();
    let n = page.shown.iter().position(|&i| page.scheme_at(i).is_some_and(|s| s.name == name)).unwrap();
    let row = a.settings_geometry().unwrap().rows.into_iter().find(|r| r.kind == RowKind::Item(n)).unwrap();
    a.settings_click(row.control.x + 1.0, row.control.y + 1.0);
    let config = saved(&mut a).unwrap();
    assert_eq!(config.appearance.light_color_scheme, name);
    assert_eq!(config.appearance.color_scheme, "Aster Dark");
}

#[test]
fn scheme_search_matches_settings_and_only_matching_palette_names() {
    let mut a = app();
    a.run(Action::Settings);
    typed(&mut a, "scheme");
    let page = a.settings.as_ref().unwrap();
    let settings: Vec<_> = page.shown.iter().filter_map(|&i| SETTINGS.get(i)).filter(|s| s.section == COLORS).map(|s| s.key).collect();
    assert_eq!(settings, ["appearance.color-scheme", "appearance.light-color-scheme", "colors.harmonious", "appearance.color-scheme-mode", "colors.generate-256"]);
    let rows: Vec<_> = page.shown.iter().filter_map(|&i| page.scheme_at(i)).collect();
    let expected = a.scheme_names().iter().filter(|name| name.to_lowercase().contains("scheme")).count();
    assert_eq!(rows.len(), expected);
    assert!(rows.iter().all(|s| s.name.to_lowercase().contains("scheme")));

    key(&mut a, Key::Escape);
    typed(&mut a, "Aster Dark");
    let page = a.settings.as_ref().unwrap();
    assert!(page.shown.iter().filter_map(|&i| page.scheme_at(i)).any(|s| s.name == "Aster Dark"));
}

fn select_vault(a: &mut App) {
    a.run(Action::Settings);
    a.show_settings_page(PAGES.iter().position(|&p| p == VAULT).unwrap());
}

fn request_vault_paste(a: &mut App) -> u64 {
    a.on_event(ctrl(Key::Char('V')));
    a.take_effects().into_iter().find_map(|effect| match effect {
        Effect::RequestVaultPaste(input) => Some(input),
        _ => None,
    }).expect("paste for this passphrase input")
}

fn unlocked_vault() -> VaultView {
    VaultView {
        configured: true, unlocked: true, entries: vec![VaultEntry { kind: aster_vault::SecretKind::Other, key: "sudo:host".into(), label: "sudo:host".into() }], error: None,
    }
}

#[test]
fn type_secret_unlocks_lists_names_and_pins_delivery_to_the_selected_pane() {
    let mut a = app();
    a.open_default_tab();
    let pane = a.focused_pane().unwrap();
    a.vault_state(VaultView { configured: true, ..Default::default() });
    a.run(Action::TypeSecret);
    assert!(a.vault_prompt.is_some());
    a.vault_prompt_text("test manifest");
    a.on_event(Event::Key { key: Key::Enter, mods: Mods::NONE, pressed: true });
    let request = a.vault_request_id();
    a.vault_state(unlocked_vault());
    a.vault_reply(request, Ok(crate::vault_settings::VaultReply::Applied));
    assert_eq!(a.overlay.as_ref().unwrap().items[0].label, "sudo:host");
    crate::support::settle(&mut a);
    a.on_event(Event::Key { key: Key::Enter, mods: Mods { shift: true, ..Mods::NONE }, pressed: true });
    let request = a.take_effects().into_iter().find_map(|e| match e {
        Effect::TypeSecret { pane: p, enter: true, entry, request } if p == pane && entry.key == "sudo:host" => Some(request),
        _ => None,
    }).unwrap();
    a.open_default_tab();
    assert!(!a.accept_type_secret(pane, request));
}

fn vault_labels(a: &App) -> Vec<&str> {
    let page = a.settings.as_ref().unwrap();
    page.shown.iter().map(|&item| match page.vault_at(item) {
        Some(row) => row.labels(&page.vault).0,
        None => SETTINGS[item].label,
    }).collect()
}

#[test]
fn vault_page_lists_controls_for_each_state_and_filters_labels() {
    let mut a = app();
    select_vault(&mut a);
    assert_eq!(vault_labels(&a), ["Set a master passphrase", "Stay unlocked for (minutes)"]);
    a.vault_state(VaultView { configured: true, error: Some(VaultIssue::WrongPassphrase), ..Default::default() });
    assert_eq!(vault_labels(&a), ["Show vault contents", "Manage vault", "Encrypt the entire config", "Stay unlocked for (minutes)"]);
    assert_eq!(a.settings.as_ref().unwrap().vault_notice(), Some(t("Wrong master passphrase")));
    a.vault_state(unlocked_vault());
    assert_eq!(vault_labels(&a), ["Manage vault", "Import key file", "sudo:host", "Encrypt the entire config", "Stay unlocked for (minutes)"]);
    typed(&mut a, "sudo:host");
    assert_eq!(vault_labels(&a), ["sudo:host"]);
    a.vault_state(VaultView { configured: true, ..Default::default() });
    assert!(!vault_labels(&a).contains(&"sudo:host"));
}

#[test]
fn vault_password_dialog_masks_input_and_retries_after_wrong_password() {
    use crate::vault_settings::VaultReply;
    let mut a = app();
    select_vault(&mut a);
    key(&mut a, Key::Enter);
    typed(&mut a, "Aя🔐");
    assert_eq!(a.settings.as_ref().unwrap().vault_dialog.as_ref().unwrap().display(0), "•••");
    assert!(!format!("{:?}", a.settings).contains("Aя"));
    key(&mut a, Key::Backspace);
    let input = request_vault_paste(&mut a);
    a.on_event(Event::VaultPasted { input, text: " ё ".into() });
    assert_eq!(a.settings.as_ref().unwrap().vault_dialog.as_ref().unwrap().display(0), "•••••");
    key(&mut a, Key::Enter);
    let effects = a.take_effects();
    assert!(effects.iter().any(|e| matches!(e, Effect::VaultCreate { passphrase } if passphrase == "Aя ё ")));
    assert!(!effects.iter().any(|e| matches!(e, Effect::SaveConfig(_) | Effect::Write { .. })));
    a.vault_state(unlocked_vault());
    a.vault_reply(a.vault_input_id, Ok(VaultReply::Applied));
    a.vault_state(VaultView { configured: true, ..Default::default() });
    select_vault(&mut a);
    key(&mut a, Key::Enter);
    typed(&mut a, "first");
    key(&mut a, Key::Enter);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::VaultUnlock { passphrase } if passphrase == "first")));
    typed(&mut a, "while waiting");
    a.vault_reply(a.vault_input_id, Err(VaultIssue::WrongPassphrase));
    let page = a.settings.as_ref().unwrap();
    assert!(page.query.is_empty());
    assert_eq!(page.vault_dialog.as_ref().unwrap().display(0), "");
    typed(&mut a, "retry");
    key(&mut a, Key::Enter);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::VaultUnlock { passphrase } if passphrase == "retry")));
}

#[test]
fn vault_show_copies_only_on_request_and_locks_away_the_value() {
    use crate::vault_settings::{VaultAction, VaultReply};
    let mut a = app();
    a.vault_state(unlocked_vault());
    select_vault(&mut a);
    typed(&mut a, "sudo:host");
    key(&mut a, Key::Enter);
    key(&mut a, Key::Enter);
    let request = a.take_effects().into_iter().find_map(|effect| match effect {
        Effect::VaultManage { request, action: VaultAction::Show(entry), .. } if entry.key == "sudo:host" => Some(request),
        _ => None,
    }).unwrap();
    a.vault_reply(request, Ok(VaultReply::Value("secret".into())));
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::SetClipboard(_))));
    a.on_event(ctrl(Key::Char('C')));
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::SetClipboard(value) if value == "secret")));
    a.vault_state(VaultView { configured: true, ..Default::default() });
    a.vault_reply(request, Ok(VaultReply::Value("stale".into())));
    assert!(a.settings.as_ref().unwrap().vault_dialog.is_none());
}

#[test]
fn vault_delete_and_erase_require_confirmation() {
    use crate::vault_settings::{VaultAction, VaultReply};
    let mut a = app();
    a.vault_state(unlocked_vault());
    select_vault(&mut a);
    typed(&mut a, "sudo:host");
    key(&mut a, Key::Delete);
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::VaultManage { .. })));
    key(&mut a, Key::Enter);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::VaultManage { action: VaultAction::Delete(entry), .. } if entry.key == "sudo:host")));
    a.vault_reply(a.vault_input_id, Ok(VaultReply::Applied));
    key(&mut a, Key::Escape);
    key(&mut a, Key::Enter);
    key(&mut a, Key::Down);
    key(&mut a, Key::Down);
    key(&mut a, Key::Enter);
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::VaultErase { .. })));
    key(&mut a, Key::Enter);
    assert!(a.take_effects().iter().any(|e| matches!(e, Effect::VaultErase { .. })));
}

#[test]
fn leaving_a_vault_dialog_discards_its_clipboard_request() {
    let mut a = app();
    a.open_default_tab();
    select_vault(&mut a);
    key(&mut a, Key::Enter);
    let input = request_vault_paste(&mut a);
    key(&mut a, Key::Escape);
    a.on_event(Event::VaultPasted { input, text: "clipboard passphrase".into() });
    assert!(a.settings.as_ref().unwrap().query.is_empty());
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::VaultCreate { .. } | Effect::Write { .. } | Effect::SaveConfig(_))));

    key(&mut a, Key::Enter);
    typed(&mut a, "discarded");
    let input = request_vault_paste(&mut a);
    a.close_settings();
    a.on_event(Event::VaultPasted { input, text: "clipboard passphrase".into() });
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::VaultCreate { .. } | Effect::Write { .. } | Effect::SaveConfig(_))));
}

fn select_tree_row(a: &mut App, kind: crate::profiles_page::TreeKind) {
    let page = a.settings.as_mut().unwrap();
    page.selected = page.shown.iter().position(|&i| page.tree_at(i).is_some_and(|r| r.kind == kind)).expect("visible profile tree row");
}

#[test]
fn group_modal_creates_edits_cancels_and_confirms_deletion() {
    use crate::profiles_page::{Header, TreeKind};
    let mut a = app();
    let mut c = a.config.clone();
    c.groups.push(crate::profile::ProfileGroup { id: "p".into(), name: "Parent".into(), ..Default::default() });
    a.set_config(c);
    a.open_profile_settings();
    select_tree_row(&mut a, TreeKind::NewProfile);
    key(&mut a, Key::Enter);
    key(&mut a, Key::Down);
    key(&mut a, Key::Enter);
    typed(&mut a, "East");
    key(&mut a, Key::Tab);
    key(&mut a, Key::Right);
    key(&mut a, Key::Tab);
    typed(&mut a, "#345678");
    key(&mut a, Key::Tab);
    typed(&mut a, "E");
    a.on_event(ctrl(Key::Enter));
    let mut config = saved(&mut a).unwrap();
    let g = &config.groups[1];
    assert_eq!((g.name.as_str(), g.parent.as_deref(), g.color.as_deref(), g.icon.as_deref()), ("East", Some("p"), Some("#345678"), Some("E")));
    let header = TreeKind::Header(Header::Group(g.id.clone()));
    config.profiles.push(Profile { id: "custom:east".into(), name: "Build".into(), group: Some("East".into()), ..Default::default() });
    a.set_config(config);
    select_tree_row(&mut a, header.clone());
    key(&mut a, Key::Char('E'));
    a.on_event(ctrl(Key::Backspace));
    typed(&mut a, "West");
    key(&mut a, Key::Escape);
    assert_eq!(a.config.groups[1].name, "East");
    key(&mut a, Key::Char('E'));
    a.on_event(ctrl(Key::Backspace));
    typed(&mut a, "West");
    a.on_event(ctrl(Key::Enter));
    assert_eq!(saved(&mut a).unwrap().profiles[0].group.as_deref(), Some("West"));
    select_tree_row(&mut a, header);
    key(&mut a, Key::Delete);
    assert!(saved(&mut a).is_none());
    key(&mut a, Key::Delete);
    let config = saved(&mut a).unwrap();
    assert_eq!(config.groups.len(), 1);
    assert_eq!(config.profiles[0].group, None);
}

#[test]
fn type_and_group_defaults_save_reset_and_reach_the_pending_launch() {
    use crate::profiles_page::{Header, TreeKind};
    let mut a = app();
    let mut config = a.config.clone();
    config.groups.push(crate::profile::ProfileGroup { id: "lab".into(), name: "Lab".into(), ..Default::default() });
    let source = Profile { id: "custom:host".into(), name: "Host".into(), ssh: Some("lab.internal".into()), group: Some("Lab".into()), ..Profile::default() };
    config.profiles.push(source.clone());
    a.set_config(config);
    a.open_profile_settings();
    a.show_profiles_tab(true);
    select_tree_row(&mut a, TreeKind::Defaults(crate::profile::ProfileKind::Ssh));
    key(&mut a, Key::Enter);
    focus_field(&mut a, "SSH", "User");
    typed(&mut a, "operator");
    a.on_event(ctrl(Key::Enter));
    let config = saved(&mut a).unwrap();
    assert_eq!(config.profile_defaults["ssh"].ssh_options.as_ref().unwrap().user.as_deref(), Some("operator"));
    a.show_profiles_tab(false);
    let group_row = TreeKind::Header(Header::Group("lab".into()));
    select_tree_row(&mut a, group_row.clone());
    key(&mut a, Key::Char('E'));
    for _ in 0..5 { key(&mut a, Key::Tab); }
    key(&mut a, Key::Enter);
    focus_field(&mut a, "SSH", "Port");
    typed(&mut a, "2222");
    a.on_event(ctrl(Key::Enter));
    assert!(saved(&mut a).is_none());
    a.on_event(ctrl(Key::Enter));
    let config = saved(&mut a).unwrap();
    assert_eq!(config.groups[0].defaults["ssh"].ssh_options.as_ref().unwrap().port, Some(2222));
    let pane = a.new_pane_in(source, None);
    let ssh = a.panes[&pane].pending.as_ref().unwrap().ssh_options.as_ref().unwrap();
    assert_eq!((ssh.user.as_deref(), ssh.port), (Some("operator"), Some(2222)));

    select_tree_row(&mut a, group_row);
    key(&mut a, Key::Char('E'));
    for _ in 0..5 { key(&mut a, Key::Tab); }
    key(&mut a, Key::Delete);
    assert!(a.settings.as_ref().unwrap().group_editor.as_ref().unwrap().defaults.contains_key("ssh"));
    key(&mut a, Key::Delete);
    a.on_event(ctrl(Key::Enter));
    assert!(saved(&mut a).unwrap().groups[0].defaults.is_empty());
    a.show_profiles_tab(true);
    select_tree_row(&mut a, TreeKind::Defaults(crate::profile::ProfileKind::Ssh));
    key(&mut a, Key::Delete);
    assert!(saved(&mut a).is_none());
    key(&mut a, Key::Delete);
    assert!(saved(&mut a).unwrap().profile_defaults.is_empty());
}

#[test]
fn shortcut_capture_accepts_buttons_wheels_and_released_modifiers() {
    let mut a = app();
    select_shortcut(&mut a, "new tab");
    key(&mut a, Key::Enter);
    a.on_event(Event::MouseDown { x: 210.0, y: 120.0, button: crate::input::MouseButton::Middle, clicks: 1 });
    key(&mut a, Key::Enter);
    assert_eq!(a.shortcut_text(Action::NewTab), "MouseMiddle");

    key(&mut a, Key::Insert);
    a.on_event(Event::Modifiers(Mods { ctrl: true, ..Mods::NONE }));
    a.on_event(Event::Wheel { dx: 0.0, dy: 1.0 });
    a.on_event(Event::Modifiers(Mods::NONE));
    key(&mut a, Key::Enter);
    assert_eq!(a.shortcut_text(Action::NewTab), "MouseMiddle, Ctrl-WheelUp");

    key(&mut a, Key::Insert);
    a.on_event(Event::Modifiers(ctrl_shift('A')));
    a.on_event(Event::Modifiers(Mods { ctrl: true, ..Mods::NONE }));
    assert!(a.settings.as_ref().unwrap().capture.is_some());
    a.on_event(Event::Modifiers(Mods::NONE));
    key(&mut a, Key::Enter);
    assert_eq!(a.shortcut_text(Action::NewTab), "MouseMiddle, Ctrl-WheelUp, Ctrl-Shift");
}

#[test]
fn hidden_palette_commands_can_be_edited_and_saved_as_an_action_id_list() {
    let mut a = app();
    a.run(Action::Settings);
    typed(&mut a, "hidden palette commands");
    assert_eq!(a.settings.as_ref().unwrap().current().unwrap().key, "palette.hidden-commands");
    key(&mut a, Key::Enter);
    typed(&mut a, "close-other-tabs, profile.shell");
    key(&mut a, Key::Enter);
    assert_eq!(saved(&mut a).unwrap().palette.hidden_commands, ["close-other-tabs", "profile.shell"]);
}

#[test]
fn environment_duplicates_follow_platform_case_rules() {
    let rows = |a: &str, b: &str| ProfileEditor::global_environment(&std::collections::BTreeMap::from([
        (a.to_owned(), "one".into()), (b.to_owned(), "two=3".into()),
    ])).environment();
    assert!(rows("KEY", " KEY ").is_err());
    for (a, b) in [("Name", "NAME"), ("straße", "STRASSE")] {
        let env = rows(a, b);
        assert_eq!(env.is_err(), cfg!(windows));
        if let Ok(env) = env { assert_eq!(env[b], "two=3"); }
    }
    let env = rows("MiXeD", "Буква").unwrap();
    assert_eq!(env["MiXeD"], "one");
    assert_eq!(env["Буква"], "two=3");
}

#[test]
fn edits_global_environment_rows_and_reads_the_legacy_table() {
    let old = Config::parse("[terminal.environment]\nLEGACY = \"previous\"").unwrap();
    assert_eq!(old.terminal.environment["LEGACY"], "previous");
    assert!(old.to_text().contains("[terminal.env]"));

    let mut a = app();
    a.run(Action::Settings);
    typed(&mut a, "environment variables");
    assert_eq!(a.settings.as_ref().unwrap().current().unwrap().key, "terminal.env");
    key(&mut a, Key::Enter);
    typed(&mut a, "FIRST=$PATH");
    key(&mut a, Key::Enter);
    typed(&mut a, "SECOND=a=b");
    a.on_event(Event::Key { key: Key::Enter, mods: Mods { ctrl: true, ..Mods::NONE }, pressed: true });
    let config = saved(&mut a).unwrap();
    assert_eq!(config.terminal.environment["FIRST"], "$PATH");
    assert_eq!(config.terminal.environment["SECOND"], "a=b");
    assert!(config.terminal.refresh_environment);
}

#[test]
fn alt_v_shows_and_hides_a_secret_in_both_vault_dialogs() {
    let alt_v = |a: &mut App| {
        a.on_event(Event::Key { key: Key::Char('V'), mods: Mods { alt: true, ..Mods::NONE }, pressed: true });
        a.on_event(Event::AltChar('м'));
    };
    let mut a = app();
    select_vault(&mut a);
    key(&mut a, Key::Enter);
    typed(&mut a, "one");
    let shown = |a: &App| a.settings.as_ref().unwrap().vault_dialog.as_ref().unwrap().display(0);
    alt_v(&mut a);
    assert_eq!(shown(&a), "one");
    alt_v(&mut a);
    assert_eq!(shown(&a), "•••");
    let mut a = app();
    a.prompt_config_unlock();
    crate::support::settle(&mut a);
    typed(&mut a, "two");
    alt_v(&mut a);
    assert_eq!(a.vault_prompt.as_ref().unwrap().display(0), "two");
}

#[test]
fn encrypted_startup_prompts_before_content_and_retries_without_leaking_input() {
    let mut a = app();
    a.prompt_config_unlock();
    let setting = SETTINGS.iter().find(|setting| matches!(setting.control, Control::ReadOnly(Info::ConfigStatus))).unwrap();
    assert_eq!(a.setting_text(setting), "Encrypted");
    assert!(!a.settings_open());
    typed(&mut a, "wrong");
    assert_eq!(a.vault_prompt.as_ref().unwrap().display(0), "•••••");
    key(&mut a, Key::Enter);
    let request = a.take_effects().into_iter().find_map(|effect| match effect {
        Effect::UnlockConfig { request, passphrase } if passphrase == "wrong" => Some(request),
        _ => None,
    }).unwrap();
    a.config_unlock_error(request, VaultIssue::WrongPassphrase);
    assert_eq!(a.vault_prompt.as_ref().unwrap().issue, Some(VaultIssue::WrongPassphrase));
    typed(&mut a, "retry");
    key(&mut a, Key::Enter);
    assert!(a.take_effects().iter().any(|effect| matches!(effect, Effect::UnlockConfig { passphrase, .. } if passphrase == "retry")));
    key(&mut a, Key::Escape);
    assert!(a.take_effects().iter().any(|effect| matches!(effect, Effect::CancelConfigUnlock)));
    assert!(a.vault_prompt.is_none());
    assert_eq!(a.setting_text(setting), "Encrypted");
}

#[test]
fn vault_change_masks_both_fields_and_discards_interrupted_input() {
    use crate::vault_settings::DialogKind;

    let mut a = app();
    select_vault(&mut a);
    for auto_lock in [false, true] {
        a.vault_state(unlocked_vault());
        a.open_vault_dialog(DialogKind::Change);
        typed(&mut a, "first");
        key(&mut a, Key::Enter);
        typed(&mut a, "second");
        let dialog = a.settings.as_ref().unwrap().vault_dialog.as_ref().unwrap();
        assert_eq!(dialog.focus, 1);
        assert_eq!(dialog.display(0), "•••••");
        assert_eq!(dialog.display(1), "••••••");
        assert!(!format!("{dialog:?}").contains("first"));
        assert!(!format!("{dialog:?}").contains("second"));
        if !auto_lock {
            key(&mut a, Key::Enter);
            assert!(a.take_effects().iter().any(|e| matches!(e, Effect::VaultChange { old, new } if old == "first" && new == "second")));
            continue;
        }

        let input = request_vault_paste(&mut a);
        a.vault_state(VaultView { configured: true, ..Default::default() });
        typed(&mut a, "remainder");
        a.on_event(Event::VaultPasted { input, text: "clipboard passphrase".into() });
        let page = a.settings.as_ref().unwrap();
        assert!(page.query.is_empty() && page.vault_dialog.is_none() && page.editing());
        key(&mut a, Key::Escape);
        assert!(!a.settings.as_ref().unwrap().editing());
        assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::VaultChange { .. } | Effect::Write { .. } | Effect::SaveConfig(_))));
    }
}

#[test]
fn profile_advanced_tab_holds_picker_settings_and_type_defaults() {
    use crate::profiles_page::TreeKind;
    let mut a = app();
    a.open_profile_settings();
    let advanced = a.settings_geometry().unwrap().profile_tabs.unwrap()[1];
    a.settings_click(advanced.x + 4.0, advanced.y + 4.0);
    let page = a.settings.as_ref().unwrap();
    assert!(page.profiles_advanced);
    let keys: Vec<_> = page.shown.iter().filter_map(|&i| SETTINGS.get(i).map(|s| s.key)).collect();
    assert_eq!(keys, ["terminal.recent-profiles", "builtin-profiles.show", "builtin-profiles.shells",
        #[cfg(windows)] "builtin-profiles.wsl", #[cfg(windows)] "builtin-profiles.vs-dev-prompt",
        "builtin-profiles.serial-ports", "builtin-profiles.containers", "builtin-profiles.ssh-config", "builtin-profiles.ssh-profiles-file",
        "builtin-profiles.profile-files", "builtin-profiles.extensions", "picker.quick-connect"]);
    assert!(page.shown.iter().any(|&i| page.tree_at(i).is_some_and(|row| row.kind == TreeKind::Defaults(crate::profile::ProfileKind::Ssh))));
    assert!(page.shown.iter().all(|&i| page.profile_at(i).is_none()));
    a.on_event(ctrl(Key::Left));
    assert!(!a.settings.as_ref().unwrap().profiles_advanced);
}

#[test]
fn source_switches_depend_on_master_and_retain_their_values() {
    let mut a = app();
    let setting = |key| SETTINGS.iter().find(|s| s.key == key).unwrap();
    let master = setting("builtin-profiles.show");
    let source = setting("builtin-profiles.serial-ports");
    a.apply_setting(source.key, Value::Boolean(false));
    a.apply_setting(master.key, Value::Boolean(false));
    assert!(a.setting_enabled(master));
    assert!(!a.setting_enabled(source));
    a.apply_setting(master.key, Value::Boolean(true));
    assert!(a.setting_enabled(source));
    assert!(!a.config.builtin_profiles.serial_ports);
}

#[test]
fn show_hidden_filter_and_header_change_the_profile_tree() {
    use crate::builtin_sources::BuiltinSource;
    let mut a = app();
    a.chrome = a.tab_chrome();
    a.open_profile_settings();
    let row_names = |a: &App| {
        let page = a.settings.as_ref().unwrap();
        page.shown.iter().filter_map(|&i| page.profile_at(i)).map(|p| (p.name.clone(), p.hidden, p.default)).collect::<Vec<_>>()
    };
    let page = a.settings.as_ref().unwrap();
    let at = page.shown.iter().position(|&i| page.tree_at(i).is_some_and(|r| r.kind == TreeKind::Header(Header::Source(BuiltinSource::Shells)))).unwrap();
    let geo = a.settings_geometry().unwrap();
    let row = geo.rows.iter().find(|r| r.kind == RowKind::Item(at)).unwrap().rect;
    let button = crate::profiles_page::layout::row_action(row, a.ui());
    a.settings_click(button.x + 2.0, button.y + 2.0);
    assert!(!a.config.builtin_profiles.shells);
    assert_eq!(row_names(&a), [("Alpha".into(), true, true)]);
    assert!(a.setting_options(Control::Profiles).iter().all(|(id, _)| id.is_empty()));
    let toggle = geo.show_hidden.unwrap();
    a.settings_click(toggle.x + 5.0, toggle.y + 5.0);
    assert_eq!(row_names(&a), [("Alpha".into(), true, true), ("Beta".into(), true, false)]);
    a.on_event(ctrl(Key::Char('H')));
    assert_eq!(row_names(&a).len(), 1);
    a.settings.as_mut().unwrap().selected = at;
    key(&mut a, Key::Char('H'));
    assert!(a.config.builtin_profiles.shells);
    assert!(row_names(&a).iter().all(|(_, hidden, _)| !hidden));
}

#[test]
fn unhiding_one_profile_enables_its_source_and_preserves_other_individual_hides() {
    let mut a = app();
    let mut config = a.config.clone();
    config.builtin_profiles.show = false;
    config.builtin_profiles.shells = false;
    config.builtin_profiles.extensions = false;
    config.hidden_profiles = vec!["local:a".into(), "local:b".into()];
    a.set_config(config);
    select_profile(&mut a, "Alpha");
    key(&mut a, Key::Char('H'));
    assert!(a.config.builtin_profiles.show && a.config.builtin_profiles.shells);
    assert!(!a.config.builtin_profiles.extensions);
    assert_eq!(a.config.hidden_profiles, ["local:b"]);
    assert!(!a.config.profile_hidden(&a.find_profile("Alpha").unwrap()));
    assert!(a.config.profile_hidden(&a.find_profile("Beta").unwrap()));
}

#[test]
fn section_values_match_the_whole_config_for_every_setting() {
    let mut config = Config::default();
    config.terminal.font_size = 15.0;
    config.appearance.opacity = 0.8;
    config.profiles.push(crate::profile::Profile::new("local:x", "X", "x.exe", &[]));
    let root = toml::Value::try_from(&config).unwrap();
    let whole = |key: &str| key.split('.').try_fold(&root, |at, part| at.get(part)).cloned();
    let mut values = ConfigValues::new(&config);
    for setting in SETTINGS.iter().filter(|s| crate::sync_settings::part(s.key).is_none()) {
        assert_eq!(values.get(setting.key).map(std::borrow::Cow::into_owned), whole(setting.key), "{}", setting.key);
    }
    for key in ["terminal", "profiles", "hotkeys", "missing.key", "terminal.missing"] {
        assert_eq!(values.get(key).map(std::borrow::Cow::into_owned), whole(key), "{key}");
    }
}

#[test]
fn unavailable_light_scheme_selects_the_effective_palette_even_in_search() {
    let mut a = app();
    let mut config = a.config().clone();
    config.appearance.color_scheme_mode = crate::config::SchemeMode::Light;
    config.appearance.light_color_scheme = "Old Dawn".to_owned();
    a.set_config(config);
    a.run(Action::Settings);
    a.show_settings_page(PAGES.iter().position(|&p| p == COLORS).unwrap());
    for query in ["", "Old Dawn"] {
        typed(&mut a, query);
        let page = a.settings.as_ref().unwrap();
        assert_eq!(page.current_item().and_then(|i| page.scheme_at(i)).map(|r| r.name.as_str()), Some("Aster Light"));
    }
    assert_eq!(a.config().appearance.light_color_scheme, "Old Dawn");
}

#[test]
fn scheme_search_keeps_the_current_scheme_after_matches_once() {
    let mut a = app();
    a.run(Action::Settings);
    a.show_settings_page(PAGES.iter().position(|&p| p == COLORS).unwrap());
    typed(&mut a, "Aster Light");
    let page = a.settings.as_ref().unwrap();
    let names: Vec<_> = page.shown.iter().filter_map(|&i| page.scheme_at(i)).map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["Aster Light", "Aster Dark"]);
}

#[test]
fn every_setting_key_has_one_row_and_one_page() {
    let mut keys = std::collections::BTreeSet::new();
    for row in SETTINGS {
        assert!(keys.insert(row.key), "duplicate key {}", row.key);
        assert_eq!(PAGES.iter().filter(|&&section| section == row.section).count(), 1, "{}", row.key);
    }
    let mut page = SettingsPage::new();
    let mut visible = std::collections::BTreeSet::new();
    for (index, section) in PAGES.iter().enumerate() {
        page.show_page(index);
        for row in page.shown.iter().filter_map(|&item| SETTINGS.get(item)) {
            assert_eq!(row.section, *section, "wrong page for {}", row.key);
            assert!(visible.insert(row.key), "repeated row {}", row.key);
        }
    }
}

#[test]
fn hints_have_no_operating_system_caveats() {
    for s in SETTINGS {
        for word in ["Windows", "Wayland", "Linux", "X11"] {
            assert!(!s.hint.contains(word), "{}: {}", s.key, s.hint);
        }
    }
}

#[test]
fn platform_settings_filter_page_and_search_together() {
    let mut page = SettingsPage::new();
    for (os, tray) in [(Os::Windows, true), (Os::Windows, false), (Os::Linux, false)] {
        page.os = os;
        page.tray_supported = Some(tray);
        for (key, available) in [("terminal.bundled-console", os == Os::Windows), ("appearance.backdrop", os == Os::Windows), ("system.url-scheme", true), ("appearance.tray", tray)] {
            let index = SETTINGS.iter().position(|row| row.key == key).unwrap();
            page.show_page(PAGES.iter().position(|&section| section == SETTINGS[index].section).unwrap());
            assert_eq!(page.shown.contains(&index), available, "{key}");
            page.query = key.into();
            page.refilter();
            assert_eq!(page.shown.contains(&index), available, "{key}");
        }
    }
}

#[test]
fn local_display_is_searchable_only_on_linux() {
    for os in [Os::Windows, Os::Linux] {
        let mut page = SettingsPage { os, ..Default::default() };
        page.show_page(PAGES.iter().position(|&section| section == SSH).unwrap());
        for query in ["", "ssh.x11-display"] {
            page.query = query.into();
            page.refilter();
            assert_eq!(page.shown.iter().filter_map(|&i| SETTINGS.get(i)).any(|s| s.key == "ssh.x11-display"), os == Os::Linux);
        }
    }
}

#[test]
fn setting_details_follow_the_same_row_only_after_a_long_hover() {
    use std::time::{Duration, Instant};
    let now = Instant::now();
    let mut tip = SettingTip::default();
    let links = SETTINGS.iter().position(|s| s.key == "system.url-scheme");
    assert!(SETTINGS.iter().filter(|s| s.details.is_some()).count() >= 30);
    assert_eq!(tip.track(links, now), None);
    assert_eq!(tip.track(links, now + Duration::from_secs(1)), None);
    assert!(!tip.reveal(now + Duration::from_millis(1199)));
    let later = now + Duration::from_millis(1200);
    assert!(tip.reveal(later));
    assert!(tip.track(links, later).unwrap().contains("aster://"));
    assert_eq!(tip.track(None, later), None);
    assert_eq!(tip.track(links, later), None);
}

#[test]
fn shortcut_chips_align_right_and_center_in_the_card() {
    for s in [1.0, 1.5, 2.0] {
        let row = ShortcutLayout::new(700.0 * s, s, vec!["Ctrl-C".into(), "Ctrl-Insert".into()], "copy", |text| text.len() as f32 * 7.0 * s);
        assert_eq!(row.chips[1].1.right(), 686.0 * s);
        for (_, chip) in row.chips {
            assert!((chip.y + chip.h * 0.5 - row.height * 0.5).abs() <= 0.5);
            assert!(chip.x > row.label_width + 14.0 * s);
        }
    }
}

#[test]
fn settings_icons_are_distinct_within_each_page() {
    let mut seen = std::collections::BTreeMap::new();
    for row in SETTINGS {
        let icon = setting_icon(row);
        assert_eq!(icon.chars().count(), 1, "{}", row.key);
        assert_ne!(icon, "\u{E713}", "{}", row.key);
        assert_eq!(seen.insert((row.section, icon), row.key), None, "{}", row.key);
    }
}

#[test]
fn profile_visibility_menu_persists_custom_and_detected_rows_below_the_filter() {
    let mut a = app();
    let mut config = a.config().clone();
    config.profiles.push(Profile { id: "custom:mine".into(), name: "Mine".into(), command: "shell".into(), ..Default::default() });
    a.set_config(config);
    a.set_viewport(1100, 900, 1.0);
    a.chrome = a.tab_chrome();
    a.open_profile_settings();
    let geo = a.settings_geometry().unwrap();
    let filter = geo.show_hidden.unwrap();
    assert_eq!(filter.x, geo.list.x);
    assert!(filter.y >= geo.profile_tabs.unwrap()[0].bottom() && filter.bottom() <= geo.list.y);
    for name in ["Mine", "Beta"] {
        let find = |app: &App| {
            let page = app.settings.as_ref().unwrap();
            page.shown.iter().position(|&i| page.profile_at(i).is_some_and(|p| p.name == name))
        };
        for hide in [true, false] {
            let i = find(&a).unwrap();
            let rect = a.settings_geometry().unwrap().rows.iter().find(|r| r.kind == RowKind::Item(i)).unwrap().rect;
            assert!(a.open_profile_visibility_menu(rect.x + 15.0, rect.y + 10.0));
            a.menu_key(Key::Home);
            a.menu_key(Key::Enter);
            let config = saved(&mut a).unwrap();
            assert_eq!(config.profile_hidden(&a.find_profile(name).unwrap()), hide);
            assert_eq!(find(&a).is_none(), hide);
            a.toggle_hidden_profile_filter();
            assert!(find(&a).is_some());
        }
    }
}

#[test]
fn hiding_a_profile_slides_the_rows_below_into_its_place() {
    use crate::motion::SLIDE;
    let mut a = app();
    let mut config = a.config().clone();
    for name in ["Mine", "Other", "Third"] {
        config.profiles.push(Profile { id: format!("custom:{}", name.to_lowercase()), name: name.into(), command: "shell".into(), ..Default::default() });
    }
    a.set_config(config);
    a.set_viewport(1100, 900, 1.0);
    a.chrome = a.tab_chrome();
    a.open_profile_settings();
    let top = |app: &App, name: &str| {
        let page = app.settings.as_ref().unwrap();
        let i = page.shown.iter().position(|&i| page.profile_at(i).is_some_and(|p| p.name == name))?;
        app.settings_geometry().unwrap().rows.iter().find(|r| r.kind == RowKind::Item(i)).map(|r| r.rect.y)
    };
    let (mine, other, third) = (top(&a, "Mine").unwrap(), top(&a, "Other").unwrap(), top(&a, "Third").unwrap());
    assert!(mine < other && other < third);

    a.toggle_profile_hidden("custom:mine");
    assert_eq!(top(&a, "Mine"), None);
    assert_eq!(top(&a, "Other"), Some(mine));
    let shift = a.settings.as_ref().unwrap().row_shift.clone().unwrap();
    assert!(!shift.offsets.contains_key("profile custom:mine"));
    assert_eq!(shift.offset("profile custom:other", shift.since), other - mine);
    assert_eq!(shift.offset("profile custom:third", shift.since), third - top(&a, "Third").unwrap());
    let halfway = shift.offset("profile custom:other", shift.since + SLIDE / 2);
    assert!(halfway > 0.0 && halfway < other - mine);
    assert_eq!(shift.offset("profile custom:other", shift.since + SLIDE), 0.0);
    assert!(shift.done(shift.since + SLIDE) && !shift.done(shift.since + SLIDE / 2));
    let geo = a.settings_geometry().unwrap();
    let max = (geo.height - geo.list.h).max(0.0);
    a.list_motion.settings.sample(geo.scroll, max, true, shift.since, &mut false);
    assert!(a.open_profile_visibility_menu(geo.list.x + 20.0, other + 10.0));
    assert_eq!(a.menu.take().unwrap().profile.as_deref(), Some("custom:other"));

    a.set_system_animations(false);
    a.toggle_profile_hidden("custom:other");
    assert_eq!(top(&a, "Other"), None);
    assert!(a.settings.as_ref().unwrap().row_shift.is_none());
}

#[test]
fn clearing_settings_search_keeps_the_field_ready_for_typing() {
    let mut a = app();
    a.chrome = a.tab_chrome();
    a.open_settings();
    typed(&mut a, "scrollback");
    let geo = a.settings_geometry().unwrap();
    assert!(geo.field.contains(geo.clear.x, geo.clear.y));
    assert!(geo.clear.right() < geo.field.right());
    a.settings_click(geo.clear.x + 3.0, geo.clear.y + 3.0);
    let page = a.settings.as_ref().unwrap();
    assert!(page.query.is_empty() && !page.editing() && page.shown.len() > 1);
    typed(&mut a, "opacity");
    assert_eq!(a.settings.as_ref().unwrap().query, "opacity");
}

#[test]
fn vault_access_masks_the_passphrase_until_revealed() {
    let mut a = app();
    a.prompt_vault_access(None);
    a.vault_prompt_text("abc");
    let dialog = a.vault_prompt.as_mut().unwrap();
    assert_eq!(dialog.display(0), "•••");
    dialog.revealed = true;
    assert_eq!(dialog.display(0), "abc");
}

#[test]
fn a_restarted_session_cannot_accept_a_pending_secret_or_reuse_its_picker() {
    let mut a = app();
    a.open_default_tab();
    let pane = a.focused_pane().unwrap();
    let p = a.panes.get_mut(&pane).unwrap();
    p.retry_launch = p.pending.take().map(Box::new);
    a.vault_state(unlocked_vault());
    a.start_type_secret();
    let value = a.overlay.as_ref().unwrap().items[0].value.clone();
    a.choose_type_secret(pane, &value, false);
    let request = a.type_secret_request.unwrap().1;
    a.restart_session(pane);
    assert!(!a.accept_type_secret(pane, request));
    a.start_type_secret();
    assert!(a.overlay.is_some());
    a.restart_session(pane);
    assert!(a.overlay.is_none());
}

#[test]
fn invalid_inline_array_cannot_move_into_another_setting() {
    let mut a = app();
    a.chrome = a.tab_chrome();
    a.open_settings();
    let item = |key| SETTINGS.iter().position(|s| s.key == key).unwrap();
    let page = a.settings.as_mut().unwrap();
    page.shown = vec![item("quick-select.patterns"), item("appearance.ui-font")];
    page.selected = 0;
    page.editing = Some(InlineEdit::setting(&a.config, "quick-select.patterns", "[".into()));
    let row = a.settings_geometry().unwrap().rows.into_iter().find(|r| r.kind == RowKind::Item(1)).unwrap().rect;
    a.settings_click(row.x + 8.0, row.y + row.h / 2.0);
    let page = a.settings.as_ref().unwrap();
    assert_eq!(page.selected, 0);
    assert!(page.notice.is_some() && page.editing.is_some());
    key(&mut a, Key::Enter);
    assert_ne!(a.config().appearance.ui_font, "[");
}

#[test]
fn the_command_duration_menu_does_not_allocate_a_row_for_every_second() {
    let mut a = app();
    a.open_settings();
    let setting = SETTINGS.iter().find(|s| s.key == "notifications.long-command-seconds").unwrap();
    let page = a.settings.as_mut().unwrap();
    page.shown = vec![SETTINGS.iter().position(|s| s.key == setting.key).unwrap()];
    page.selected = 0;
    a.open_choice_menu(setting);
    let menu = a.settings.as_ref().unwrap().choice_menu.as_ref().unwrap();
    assert!(menu.options.len() < 100);
    a.step_choice_menu(100_000);
    let index = a.settings.as_ref().unwrap().choice_menu.as_ref().unwrap().index;
    assert_eq!(index, 86400);
    a.accept_choice(index);
    assert_eq!(a.config.notifications.long_command_seconds, 86400);
}

#[test]
fn list_display_formats_once_until_config_changes() {
    let mut a = app();
    let setting = SETTINGS.iter().find(|s| s.key == "key-tables").unwrap();
    for name in ["first", "second"] {
        a.set_config(Config::parse(&format!("[key-tables.{name}]\ncopy=['F8']")).unwrap());
        let expected = a.setting_text(setting);
        assert!(expected.contains(name));
        LIST_FORMATS.set(0);
        for _ in 0..3 {
            let mut values = ConfigValues::new(&a.config);
            values.display = Some(std::mem::take(&mut a.settings_display));
            assert_eq!(values.list_text(setting), expected);
            a.settings_display = values.display.take().unwrap();
        }
        assert_eq!(LIST_FORMATS.get(), 1);
    }
}

#[test]
fn editable_settings_never_serialize_the_root_and_display_values_expire() {
    let mut a = app();
    let mut config = a.config.clone();
    config.vault.sealed = "x".repeat(1024);
    config.profiles.push(Profile::new("extra", "Extra", "shell", &[]));
    let mut values = ConfigValues::new(&config);
    values.display = Some(Default::default());
    for setting in SETTINGS.iter().filter(|s| !matches!(s.control, Control::Run { .. } | Control::ReadOnly(_))) {
        assert!(values.displayed(setting.key).is_some(), "{}", setting.key);
        assert!(values.root.is_none(), "{}", setting.key);
    }
    assert!(values.sections.iter().all(|(name, _)| *name != "vault"));
    a.settings_display = values.display.take().unwrap();
    let mut cached = ConfigValues::new(&config);
    cached.display = Some(std::mem::take(&mut a.settings_display));
    assert_eq!(cached.displayed("window.columns").unwrap().as_integer(), Some(i64::from(config.window.columns)));
    assert!(cached.sections.is_empty());
    a.settings_display = cached.display.take().unwrap();
    config.window.columns = 96;
    a.set_config(config);
    assert!(a.settings_display.is_empty());
    a.settings_display.insert("window.columns", DisplayEntry::Raw(Value::Integer(1)));
    a.push_save_config();
    assert!(a.settings_display.is_empty());
}

#[test]
fn settings_page_sources_follow_global_and_local_queries() {
    let mut a = app();
    a.run(Action::Settings);
    let page = a.settings.as_mut().unwrap();
    let index = |name| PAGES.iter().position(|&p| p == name).unwrap();
    for section in [PROFILES, EXTENSIONS, SEARCH, SHORTCUTS, COLORS, VAULT] {
        page.show_page(index(section));
        assert_eq!(page.tree.is_empty(), section != PROFILES);
        if section == EXTENSIONS { assert!(page.shown.is_empty()); }
        if section == SHORTCUTS { assert!(page.shown.iter().any(|&i| page.shortcut(i).is_some())); }
        if section == COLORS { assert!(page.shown.iter().any(|&i| page.scheme_at(i).is_some())); }
    }
    page.show_page(index(SEARCH));
    page.query = "Alpha".into();
    page.refilter();
    assert!(page.shown.iter().any(|&i| page.profile_at(i).is_some_and(|p| p.id == "local:a")));
    page.query.clear();
    page.refilter();
    assert!(page.tree.is_empty());
    assert!(page.shown.iter().all(|&i| page.section(i) == SEARCH));
}

#[test]
fn target_geometry_reveals_offscreen_shortcuts_without_copying_every_row() {
    let mut a = app();
    a.run(Action::from_id("settings-tab.shortcuts").unwrap());
    let full = a.settings_geometry().unwrap();
    let target = a.settings_target().unwrap();
    assert!(target.rows.len() < full.rows.len());
    let last = full.rows.iter().rev().find_map(|r| match r.kind { RowKind::Item(n) => Some(n), _ => None }).unwrap();
    a.settings.as_mut().unwrap().selected = last;
    a.reveal_selected();
    let shown = a.settings_target().unwrap();
    assert!(shown.scroll > 0.0);
    assert!(shown.rows.iter().any(|r| r.kind == RowKind::Item(last)));
    a.settings.as_mut().unwrap().selected = 0;
    a.reveal_selected();
    assert_eq!(a.settings_target().unwrap().scroll, 0.0);
}

#[test]
fn click_uses_presented_row_mid_scroll_settings() {
    let mut a = app();
    a.set_viewport(1000, 400, 1.0);
    a.chrome = a.tab_chrome();
    a.run(Action::Settings);
    let geo = a.settings_geometry().unwrap();
    let start = std::time::Instant::now();
    let max = geo.height - geo.list.h;
    let target = 160.0_f32.min(max);
    a.settings.as_mut().unwrap().scroll = target;
    a.list_motion.settings.retarget(0.0, target, true, start);
    let offset = a.list_motion.settings.sample(target, max, true, start + crate::motion::SLIDE / 8, &mut false);
    let (item, rect) = geo.rows.iter().find_map(|r| match r.kind {
        RowKind::Item(i) if r.rect.y > geo.list.y + offset && r.rect.bottom() < geo.list.bottom() + offset => Some((i, r.rect)),
        _ => None,
    }).unwrap();
    a.settings_click(rect.x + 24.0, rect.y + rect.h / 2.0 - offset.round());
    assert_eq!(a.settings.as_ref().unwrap().selected, item);
}

#[test]
fn plain_moves_reuse_measurements_until_notice_changes() {
    let mut a = app();
    let mut g = aster_gfx::text::Gfx::new(crate::support::Mono, 1024);
    a.run(Action::Settings);
    a.frame(&mut g, false);
    a.frame(&mut g, false);
    LIST_WORK.set((0, 0));
    for _ in 0..50 {
        for k in [Key::Down, Key::Up] {
            key(&mut a, k);
            a.frame(&mut g, false);
        }
    }
    assert_eq!(LIST_WORK.get(), (0, 0));
    for notice in [Some("detail".into()), None] {
        a.settings.as_mut().unwrap().notice = notice;
        a.frame(&mut g, false);
        assert!(LIST_WORK.replace((0, 0)).0 > 0);
    }
}

#[test]
fn stale_chip_cannot_steal_another_binding() {
    for timeout in [false, true] {
        let mut a = app();
        a.set_shortcuts(Action::NewTab, Some(vec!["Ctrl-J".into(), "Ctrl-K".into()]));
        select_shortcut(&mut a, "new tab");
        let revision = a.keymap.bindings_of(&Action::NewTab).nth(1).unwrap().clone();
        let target = Target::Chip(crate::ui_target::Target { id: 1, revision });
        a.settings.as_mut().unwrap().capture = Some(Capture::new(Action::NewTab, target));
        a.capture_key(Key::Char('P'), ctrl_shift('P'));
        let mut config = a.config.clone();
        let mut keys = config.hotkeys["new-tab"].clone();
        if timeout { keys.reverse(); } else { keys.pop(); }
        config.hotkeys.insert("new-tab".into(), keys);
        a.set_config(config.clone());
        a.take_effects();
        if timeout { a.expire_shortcut_capture(a.shortcut_capture_deadline().unwrap()); }
        else { a.capture_key(Key::Enter, Mods::NONE); }
        assert_eq!(a.config.hotkeys, config.hotkeys);
        assert!(a.settings.as_ref().unwrap().notice.is_some());
        assert!(saved(&mut a).is_none());
    }
}

#[test]
fn profile_id_wins_over_another_name_in_both_orders() {
    for reverse in [false, true] {
        let mut a = app();
        let mut config = a.config.clone();
        let profile = |id: &str, name: &str| Profile { id: id.into(), name: name.into(), command: "shell".into(), ..Profile::default() };
        config.profiles = vec![profile("a", "b"), profile("b", "Lab")];
        if reverse { config.profiles.reverse(); }
        config.terminal.profile = "b".into();
        config.picker.new_tab_menu = vec!["b".into()];
        a.set_config(config);
        a.open_default_tab();
        assert_eq!(a.panes[&a.focused_pane().unwrap()].profile.id, "b");
        assert_eq!(a.filtered_profile_picks(crate::picker::ProfileFilter::TabMenu)[0].label, "Lab");
        select_profile(&mut a, "b");
        key(&mut a, Key::Delete);
        key(&mut a, Key::Delete);
        assert_eq!(a.config.terminal.profile, "b");
        assert_eq!(a.config.profiles.len(), 1);
        a.config.terminal.profile = "Lab".into();
        a.edit_profile_settings_row("b");
        a.settings.as_mut().unwrap().editor.as_mut().unwrap().tabs[0].fields[0].value = "New".into();
        a.on_event(ctrl(Key::Enter));
        assert_eq!(a.config.terminal.profile, "b");
        assert_eq!(a.config.profiles[0].name, "New");
    }
}

fn edit_background(a: &mut App) {
    a.open_settings();
    let page = a.settings.as_mut().unwrap();
    page.show_page(PAGES.iter().position(|p| *p == APPEARANCE).unwrap());
    page.selected = page.shown.iter().position(|&i| SETTINGS[i].key == "appearance.background-image").unwrap();
    a.begin_edit();
    a.settings_text("image.png");
}

#[test]
fn scheme_refresh_does_not_redirect_background_path_to_font() {
    let mut a = app();
    let font = a.config.terminal.font.clone();
    edit_background(&mut a);
    a.sync_scheme_rows();
    assert_eq!(a.settings.as_ref().unwrap().current().unwrap().key, "appearance.background-image");
    a.settings_key(Key::Tab, Mods::NONE);
    let config = saved(&mut a).unwrap();
    assert_eq!(config.appearance.background_image, "image.png");
    assert_eq!(config.terminal.font, font);
}

#[test]
fn hidden_or_changed_setting_keeps_its_draft() {
    let mut a = app();
    edit_background(&mut a);
    a.settings.as_mut().unwrap().shown.clear();
    a.show_settings_page(0);
    assert_eq!(a.settings.as_ref().unwrap().edit_text(), "image.png");
    a.sync_scheme_rows();
    let mut config = a.config.clone();
    config.appearance.background_image = "other.png".into();
    a.set_config(config);
    a.commit_edit();
    assert_eq!(a.settings.as_ref().unwrap().edit_text(), "image.png");
    assert_eq!(a.config.appearance.background_image, "other.png");
    assert!(saved(&mut a).is_none());
}

#[test]
fn sync_snapshot_name_cannot_become_a_setting() {
    let mut a = app();
    edit_background(&mut a);
    a.settings.as_mut().unwrap().editing = Some(InlineEdit::NewSyncSnapshot("backup".into()));
    a.commit_edit();
    assert_eq!(a.settings.as_ref().unwrap().edit_text(), "backup");
    assert!(saved(&mut a).is_none());
}

#[test]
fn saving_stale_form_does_not_restore_deleted_profile() {
    for case in 0..3 {
        let mut a = app();
        let mut config = a.config.clone();
        let profile = |id: &str| Profile { id: id.into(), name: id.into(), command: "shell".into(), ..Profile::default() };
        config.profiles = vec![profile("first"), profile("second")];
        a.set_config(config.clone());
        select_profile(&mut a, "first");
        key(&mut a, Key::Enter);
        typed(&mut a, " edited");
        match case {
            0 => { config.profiles.remove(0); }
            1 => config.profiles[0].command = "other".into(),
            _ => config.profiles[1].command = "other".into(),
        }
        a.set_config(config.clone());
        a.take_effects();
        a.on_event(ctrl(Key::Enter));
        if case == 2 {
            assert_eq!(a.config.profiles[0].name, "first edited");
            assert_eq!(a.config.profiles[1].command, "other");
            assert!(saved(&mut a).is_some());
        } else {
            assert_eq!(a.config.profiles, config.profiles);
            assert!(a.settings.as_ref().unwrap().editor.as_ref().unwrap().error.is_some());
            assert!(saved(&mut a).is_none());
        }
    }
}

#[test]
fn unchanged_word_separators_do_not_emit_save() {
    let mut a = app();
    a.open_settings();
    let page = a.settings.as_mut().unwrap();
    page.shown = vec![SETTINGS.iter().position(|s| s.key == "terminal.word-separator").unwrap()];
    page.selected = 0;
    let original = a.config.terminal.word_separator.clone();
    a.begin_edit();
    a.commit_edit();
    assert_eq!(a.config.terminal.word_separator, original);
    assert!(saved(&mut a).is_none());
    a.begin_edit();
    a.settings_key(Key::Backspace, Mods { ctrl: true, ..Mods::NONE });
    a.settings_text(" . ");
    a.commit_edit();
    assert_eq!(saved(&mut a).unwrap().terminal.word_separator, " . ");
}

#[test]
fn hidden_snippet_ids_with_commas_round_trip() {
    let mut a = app();
    let ids = ["snippet:foo,bar", " x ", "[id", ""].map(str::to_owned).to_vec();
    a.config.palette.hidden_commands = ids.clone();
    a.open_settings();
    typed(&mut a, "hidden palette commands");
    a.begin_edit();
    let shown = a.settings.as_ref().unwrap().edit_text();
    assert!(shown.starts_with('['));
    a.commit_edit();
    assert_eq!(a.config.palette.hidden_commands, ids);
    assert!(saved(&mut a).is_none());
    a.begin_edit();
    *a.settings.as_mut().unwrap().editing.as_mut().unwrap().text_mut() = "[1]".into();
    a.commit_edit();
    assert!(a.settings.as_ref().unwrap().notice.is_some());
    *a.settings.as_mut().unwrap().editing.as_mut().unwrap().text_mut() = r#"["snippet:foo,bar", " x "]"#.into();
    a.commit_edit();
    assert_eq!(saved(&mut a).unwrap().palette.hidden_commands, ids[..2]);
}

#[test]
fn captured_keypad_binding_survives_reload() {
    for k in [Key::Apps, Key::NumPlus, Key::NumMinus, Key::NumStar, Key::NumSlash] {
        let mut a = app();
        select_shortcut(&mut a, "new tab");
        key(&mut a, Key::Enter);
        let mods = Mods { ctrl: true, ..Mods::NONE };
        a.capture_key(k, mods);
        key(&mut a, Key::Enter);
        let config = saved(&mut a).unwrap();
        let mut map = crate::keymap::Keymap::new(&config.hotkeys);
        assert_eq!(map.press(Chord { key: k, mods }), crate::keymap::Outcome::Action(Action::NewTab));
    }
}

#[test]
fn invalid_capture_keeps_current_binding() {
    let mut a = app();
    select_shortcut(&mut a, "new tab");
    key(&mut a, Key::Enter);
    a.capture_key(Key::F(25), Mods::NONE);
    key(&mut a, Key::Enter);
    assert!(a.settings.as_ref().unwrap().notice.is_some());
    assert!(saved(&mut a).is_none());
    assert_eq!(a.shortcut_text(Action::NewTab), "Ctrl-Shift-T");
}

#[test]
fn a_narrow_settings_view_offers_every_page_by_mouse_and_keyboard() {
    let mut a = app();
    a.set_viewport(1200, 800, 1.0);
    a.chrome = a.tab_chrome();
    a.run(Action::Settings);
    assert!(a.settings_geometry().unwrap().page_menu.is_none());
    a.set_viewport(404, 312, 1.0);
    a.chrome = a.tab_chrome();
    let geo = a.settings_geometry().unwrap();
    assert!(geo.pages.is_empty());
    let r = geo.page_menu.unwrap();
    let vault = PAGES.iter().position(|&p| p == VAULT).unwrap();
    a.settings_click(r.x + 2.0, r.y + 2.0);
    let menu = a.menu_geometry().unwrap();
    assert_eq!(menu.rows.len(), PAGES.len());
    assert!(menu.frame.bottom() <= 312.0);
    let row = menu.rows[vault].1;
    a.menu_click(row.x + 2.0, row.y + 2.0);
    assert_eq!(a.settings.as_ref().unwrap().page, vault);
    for (opener, mods) in [(Key::Apps, Mods::NONE), (Key::F(10), Mods { shift: true, ..Mods::NONE })] {
        let before = a.settings.as_ref().unwrap().page;
        a.on_event(Event::Key { key: opener, mods, pressed: true });
        assert_eq!(a.menu.as_ref().unwrap().selected, Some(before));
        key(&mut a, Key::Up);
        key(&mut a, Key::Enter);
        assert!(a.menu.is_none());
        assert_eq!(a.settings.as_ref().unwrap().page, before - 1);
    }
}

#[test]
fn a_low_settings_view_lists_pages_in_a_menu_instead_of_squeezing_them() {
    let mut a = app();
    a.run(Action::Settings);
    for height in [800, 600, 450, 350, 250] {
        a.set_viewport(1200, height, 1.0);
        a.chrome = a.tab_chrome();
        let geo = a.settings_geometry().unwrap();
        assert!(geo.pages.is_empty() == geo.page_menu.is_some(), "{height}");
        assert!(geo.pages.iter().all(|r| r.h >= 20.0), "{height}");
        assert_eq!(geo.page_menu.is_some(), height < 450, "{height}");
    }
}

fn edit_setting(a: &mut App, key_name: &str, text: &str) {
    a.settings = None;
    a.run(Action::Settings);
    let index = SETTINGS.iter().position(|s| s.key == key_name).unwrap();
    let page = a.settings.as_mut().unwrap();
    page.show_page(PAGES.iter().position(|&p| p == SETTINGS[index].section).unwrap());
    page.selected = page.shown.iter().position(|&i| i == index).unwrap();
    a.begin_edit();
    *a.settings.as_mut().unwrap().editing.as_mut().unwrap().text_mut() = text.into();
    a.commit_edit();
}

#[test]
fn an_unreadable_global_hotkey_is_refused_where_it_is_typed() {
    let mut a = app();
    let before = a.config().appearance.global_hotkey.clone();
    edit_setting(&mut a, "appearance.global-hotkey", "Foo-Bar");
    assert_eq!(a.config().appearance.global_hotkey, before);
    let page = a.settings.as_ref().unwrap();
    assert!(page.notice.is_some());
    assert_eq!(page.edit_text(), "Foo-Bar");
    for text in ["", "Ctrl-Alt-T"] {
        edit_setting(&mut a, "appearance.global-hotkey", text);
        assert_eq!(a.config().appearance.global_hotkey, text);
        assert!(a.settings.as_ref().unwrap().editing.is_none() && a.settings.as_ref().unwrap().notice.is_none());
    }
}

#[test]
fn text_that_is_not_a_number_keeps_the_draft_and_names_the_range() {
    let mut a = app();
    let before = a.config().terminal.font_size;
    for text in ["abc", "inf", "NaN"] {
        edit_setting(&mut a, "terminal.font-size", text);
        let page = a.settings.as_ref().unwrap();
        assert_eq!(page.edit_text(), text);
        assert!(page.notice.as_deref().unwrap().starts_with("Enter a number from "));
        assert_eq!(a.config().terminal.font_size, before);
    }
    edit_setting(&mut a, "terminal.font-size", "");
    assert!(a.settings.as_ref().unwrap().editing.is_none());
    assert_eq!(a.config().terminal.font_size, before);
    edit_setting(&mut a, "terminal.font-size", "17");
    assert_eq!(a.config().terminal.font_size, 17.0);
}

#[test]
fn the_russian_sync_location_is_not_named_like_the_vault_page() {
    crate::i18n::set_language("ru");
    let vault = t(VAULT).to_owned();
    let location = t(SETTINGS.iter().find(|s| s.key == "sync.backend").unwrap().label).to_owned();
    crate::i18n::set_language("en");
    assert_ne!(location, vault);
}

#[test]
fn the_first_tab_shows_the_first_row_and_typing_returns_to_the_search_field() {
    let mut a = app();
    let appearance = PAGES.iter().position(|&p| p == APPEARANCE).unwrap();
    for first in [Key::Tab, Key::Down] {
        a.settings = None;
        a.run(Action::Settings);
        a.show_settings_page(appearance);
        key(&mut a, first);
        let page = a.settings.as_ref().unwrap();
        assert_eq!((page.selected, page.focus_visible), (0, true));
        key(&mut a, first);
        assert_eq!(a.settings.as_ref().unwrap().selected, 1);
    }
    typed(&mut a, "font");
    assert!(!a.settings.as_ref().unwrap().focus_visible);
    key(&mut a, Key::Down);
    let page = a.settings.as_ref().unwrap();
    assert_eq!((page.selected, page.focus_visible), (0, true));
}

#[test]
fn descriptions_write_shortcuts_like_the_menus_do() {
    crate::i18n::set_language("ru");
    let mixed: Vec<_> = SETTINGS.iter().flat_map(|s| [s.hint, t(s.hint)]).filter(|text| ["Ctrl+", "Shift+", "Alt+"].iter().any(|m| text.contains(m))).collect();
    crate::i18n::set_language("en");
    assert!(mixed.is_empty(), "{mixed:?}");
}

#[test]
fn long_setting_names_wrap_and_grow_the_card_in_narrow_windows() {
    crate::i18n::set_language("ru");
    let mut config = Config::default();
    config.appearance.language = "ru".into();
    let mut a = crate::support::ready(config);
    a.on_event(Event::Resized { width: 420, height: 640 });
    a.run(Action::Settings);
    a.show_settings_page(PAGES.iter().position(|&p| p == PROFILES).unwrap());
    let mut g = aster_gfx::text::Gfx::new(crate::support::Mono, 512);
    a.frame(&mut g, false);
    let page = a.settings.as_ref().unwrap();
    let longest = page.name_rows.iter().max_by_key(|(_, lines)| lines.len()).unwrap();
    let whole = longest.1.concat() == t(SETTINGS[*longest.0].label);
    let geo = a.settings_geometry().unwrap();
    let height = geo.rows.iter().find(|r| matches!(r.kind, RowKind::Item(n) if page.shown[n] == *longest.0)).unwrap().rect.h;
    crate::i18n::set_language("en");
    assert!(longest.1.len() > 1 && whole);
    assert!(height >= 24.0 + 20.0 * longest.1.len() as f32 + 16.0 * page.hint_rows[longest.0].len() as f32);
}

#[test]
fn vault_rows_wrap_their_text_in_narrow_windows() {
    let mut a = crate::support::ready(Config::default());
    a.on_event(Event::Resized { width: 420, height: 640 });
    a.run(Action::Settings);
    a.show_settings_page(PAGES.iter().position(|&p| p == VAULT).unwrap());
    let mut g = aster_gfx::text::Gfx::new(crate::support::Mono, 512);
    a.frame(&mut g, false);
    let page = a.settings.as_ref().unwrap();
    let item = page.shown.iter().copied().find(|&i| page.vault_at(i) == Some(VaultRow::Create)).unwrap();
    assert!(page.hint_rows[&item].len() > 1);
    assert!(page.hint_rows[&item].concat().ends_with("credential store"));
}

#[test]
fn a_reset_shortcut_stays_reset_after_reload() {
    use crate::config::IncludedFile;
    use crate::config_layers::SYSTEM;
    let keys = "new-tab = ['F9']";
    let include = |text: String| vec![IncludedFile::parse("base", &text).unwrap()];
    let cases = [
        ("main", format!("[hotkeys]\n{keys}"), vec![], false),
        ("platform", format!("[{SYSTEM}.hotkeys]\n{keys}"), vec![], false),
        ("both", format!("[hotkeys]\n{keys}\n[{SYSTEM}.hotkeys]\nnew-tab = ['F8']"), vec![], true),
        ("included", String::new(), include(format!("[hotkeys]\n{keys}")), true),
        ("included platform", String::new(), include(format!("[{SYSTEM}.hotkeys]\n{keys}")), true),
        ("included and main", "[hotkeys]\nnew-tab = ['F8']".to_string(), include(format!("[hotkeys]\n{keys}")), true),
    ];
    let expected = crate::keymap::Keymap::new(&Default::default()).bindings_of(&Action::NewTab).cloned().collect::<Vec<_>>();
    for (name, text, files, explicit) in cases {
        let mut a = app();
        a.set_config(Config::parse_with(&text, files.clone()).unwrap());
        assert_ne!(a.keymap.bindings_of(&Action::NewTab).cloned().collect::<Vec<_>>(), expected);
        a.set_shortcuts(Action::NewTab, None);
        let text = a.take_effects().into_iter().find_map(|e| if let Effect::SaveConfig(text) = e { Some(text) } else { None }).unwrap();
        let again = Config::parse_with(&text, files.clone()).unwrap();
        assert_eq!(again.hotkeys.contains_key("new-tab"), explicit, "{name}: {text}");
        assert_eq!(again.included, files);
        a.set_config(again);
        assert_eq!(a.keymap.bindings_of(&Action::NewTab).cloned().collect::<Vec<_>>(), expected, "{name}: {text}");
    }
}

#[test]
fn choosing_a_scheme_updates_open_and_stashed_color_pages() {
    for stashed in [false, true] {
        let mut a = app();
        a.open_default_tab();
        a.run(Action::SettingsTab(PAGES.iter().position(|page| *page == COLORS).unwrap()));
        let current = a.current_scheme().to_owned();
        let chosen = a.scheme_names().into_iter().find(|name| *name != current).unwrap();
        if stashed { a.activate(0); a.track_tab(); }
        assert_eq!(a.settings.is_none(), stashed);
        a.take_effects();
        a.run(Action::SelectColorScheme);
        a.choose(crate::overlay::OverlayKind::Schemes, chosen.clone());
        assert_eq!(a.current_scheme(), chosen);
        assert_eq!(a.palette, a.extended_palette(a.scheme(&chosen).unwrap()));
        let page = a.settings.as_ref().or(a.settings_stash.as_ref()).unwrap();
        assert_eq!(page.effective_scheme, chosen);
        assert!(saved(&mut a).is_some());
    }
}

#[test]
fn a_failed_font_style_list_is_reported_and_requested_again() {
    let mut a = App::new(Config::default(), vec![], true, None, std::sync::Arc::new(|| {}));
    a.open_settings();
    let setting = SETTINGS.iter().find(|s| s.key == "terminal.font-weight").unwrap();
    let requested = |a: &mut App| {
        a.open_choice_menu(setting);
        a.take_effects().into_iter().find_map(|e| if let crate::app::Effect::ListFontFaces(family) = e { Some(family) } else { None })
    };
    let family = requested(&mut a).unwrap();
    assert_eq!(requested(&mut a), None);
    a.font_faces_failed("Another font", "no thread");
    assert_eq!(a.settings.as_ref().unwrap().notice, None);
    a.font_faces_failed(&family, "no thread");
    assert!(a.settings.as_ref().unwrap().notice.as_ref().unwrap().contains("no thread"));
    assert_eq!(requested(&mut a), Some(family));
}

#[test]
fn system_action_errors_are_shown_with_and_without_the_settings_page() {
    let reports: [fn(&mut App, &str); 5] = [App::installation_error, App::start_menu_shortcut_error, App::launcher_error, App::default_terminal_error, App::settings_file_error];
    for report in reports {
        let mut a = app();
        a.open_default_tab();
        report(&mut a, "broken disk");
        assert!(a.tab_toast.as_ref().is_some_and(|toast| toast.text.contains("broken disk")));
        a.tab_toast = None;
        a.run(Action::Settings);
        report(&mut a, "broken disk");
        assert!(a.settings.as_ref().unwrap().notice.as_ref().is_some_and(|notice| notice.contains("broken disk")));
        assert!(a.tab_toast.is_none());
    }
}

#[test]
fn layout_profile_rows_follow_the_interface_language() {
    let mut a = app();
    let mut config = a.config.clone();
    config.profiles.push(Profile {
        id: "layout".into(), name: "Desk".into(),
        layout: Some(crate::session::ProfileLayout::Pane { profile: "local:a".into(), cwd: None, options: Default::default() }),
        ..Default::default()
    });
    a.set_config(config.clone());
    a.run(Action::Settings);
    let detail = |a: &App| a.settings.as_ref().unwrap().profiles.iter().find(|row| row.id == "layout").unwrap().detail_text().to_owned();
    assert_eq!(detail(&a), "Layout");
    config.appearance.language = "ru".into();
    a.set_config(config);
    let translated = detail(&a);
    let expected = crate::i18n::t("Layout").to_owned();
    crate::i18n::set_language("en");
    assert_ne!(expected, "Layout");
    assert_eq!(translated, expected);
}

#[test]
fn a_refused_global_hotkey_is_named_unless_another_one_replaced_it() {
    let mut a = crate::support::ready(Config::default());
    a.config.appearance.global_hotkey = "Ctrl-F9".into();
    a.global_hotkey_refused("Ctrl-F8");
    assert!(a.tab_toast.is_none());
    a.global_hotkey_refused("Ctrl-F9");
    assert!(a.tab_toast.is_some());
    a.tab_toast = None;
    a.run(Action::Settings);
    a.global_hotkey_refused("Ctrl-F9");
    assert!(a.settings.as_ref().unwrap().notice.as_ref().unwrap().contains("Ctrl-F9"));
    assert!(a.tab_toast.is_none());
}

#[test]
fn a_refused_default_hotkey_is_named_only_on_the_settings_page() {
    let mut a = crate::support::ready(Config::default());
    let key = a.config.appearance.global_hotkey.clone();
    a.global_hotkey_refused(&key);
    assert!(a.tab_toast.is_none());
    a.run(Action::Settings);
    a.global_hotkey_refused(&key);
    assert!(a.settings.as_ref().unwrap().notice.as_ref().unwrap().contains(&key));
}

#[test]
fn sync_status_says_that_snapshots_of_an_encrypted_config_are_not_encrypted() {
    use crate::sync::Backend;
    let mut a = app();
    let note = t("Snapshots are stored without encryption");
    for encrypted in [false, true] {
        for backend in [Backend::Off, Backend::Folder, Backend::Git, Backend::Https] {
            a.config.vault.encrypt_config = encrypted;
            a.config.sync.backend = backend;
            for folder in ["", "C:/sync"] {
                a.config.sync.folder = folder.into();
                assert_eq!(a.sync_status_text().contains(note), encrypted && backend != Backend::Off, "{encrypted} {backend:?} {folder}");
            }
        }
    }
}

#[test]
fn an_open_profile_editor_keeps_its_page_until_it_is_finished() {
    let pages: [fn(&mut App); 2] = [|a| a.search_settings("cursor".into()), |a| a.run(Action::SettingsTab(0))];
    for open in pages {
        let mut a = app();
        select_profile(&mut a, "Alpha");
        key(&mut a, Key::Enter);
        let before = a.settings.as_ref().map(|page| (page.page, page.query.clone())).unwrap();
        a.tab_toast = None;
        open(&mut a);
        let page = a.settings.as_ref().unwrap();
        assert!(page.editor.is_some());
        assert_eq!((page.page, page.query.clone()), before);
        assert!(a.tab_toast.is_some());
    }
}

#[test]
fn a_captured_shortcut_names_the_ones_it_cannot_live_with() {
    let mut a = app();
    let mut config = a.config().clone();
    config.hotkeys.insert("copy".into(), vec!["Ctrl-K C".into()]);
    a.set_config(config);
    let ctrl = Mods { ctrl: true, ..Mods::NONE };
    let capture = |a: &mut App, chords: &[(Key, Mods)]| {
        a.settings.as_mut().unwrap().capture = Some(Capture::new(Action::NewWindow, Target::Add));
        for &(key, mods) in chords { a.capture_key(key, mods); }
        a.expire_shortcut_capture(a.shortcut_capture_deadline().unwrap());
        a.settings.as_ref().unwrap().notice.clone()
    };
    select_shortcut(&mut a, "new window");
    let notice = capture(&mut a, &[(Key::Char('P'), ctrl_shift('P')), (Key::Char('X'), Mods::NONE)]).unwrap();
    assert!(notice.contains("Ctrl-Shift-P X") && notice.contains("Show command selector"), "{notice}");
    let notice = capture(&mut a, &[(Key::Char('K'), ctrl)]).unwrap();
    assert!(notice.contains("Ctrl-K C") && notice.contains(&Action::Copy.label()), "{notice}");
    assert_eq!(capture(&mut a, &[(Key::F(9), ctrl)]), None);
}

#[test]
fn a_typed_number_is_kept_and_only_arrows_snap_to_the_step() {
    let mut a = app();
    a.run(Action::Settings);
    for (setting, typed, stored) in [("terminal.scrollback-lines", "1500", 1500.0), ("terminal.scrollback-lines", "9000000", 1_000_000.0), ("appearance.opacity", "83%", 0.83), ("appearance.profile-sidebar-width", "301", 301.0)] {
        let item = SETTINGS.iter().position(|s| s.key == setting).unwrap();
        let page = a.settings.as_mut().unwrap();
        page.show_page(PAGES.iter().position(|p| *p == SETTINGS[item].section).unwrap());
        page.selected = page.shown.iter().position(|&i| i == item).unwrap();
        a.write_setting(typed);
        let value = get(a.config(), setting).unwrap();
        let value = value.as_float().unwrap_or_else(|| value.as_integer().unwrap() as f64);
        assert!((value - stored).abs() < 0.001, "{setting}: {value}");
    }
    key(&mut a, Key::Right);
    assert_eq!(a.config().appearance.profile_sidebar_width, 320.0);
}

#[test]
fn a_failed_save_is_shown_for_an_encrypted_file_too() {
    let mut a = app();
    a.set_config_encrypted(true);
    let status = SETTINGS.iter().find(|s| matches!(s.control, Control::ReadOnly(Info::ConfigStatus))).unwrap();
    assert_eq!(a.setting_text(status), "Encrypted");
    a.set_config_status(ConfigStatus::Unsaved("denied".into()));
    assert_eq!(a.setting_text(status), "denied");
}
