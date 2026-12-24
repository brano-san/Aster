use super::*;
use crate::config::Config;
use crate::keymap::{Action as KeyAction, Chord, Outcome};

fn app() -> App {
    let mut app = App::new(Config::default(), vec![crate::profile::Profile::new("local:shell", "Shell", "shell", &[])], true, None, Arc::new(|| {}));
    app.open_default_tab();
    app.take_effects();
    let manifest = Manifest::parse(r#"
id = "hello"
name = "Hello"
version = "1"
command = "hello.exe"
[[commands]]
id = "hello.greet"
title = "Greet"
shortcut = "Ctrl+Alt+G"
menu = "terminal"
[[commands]]
id = "hello.close"
title = "Say goodbye"
menu = "tab"
"#).unwrap();
    app.set_extensions(Arc::new(Snapshot {
        installed: vec![Installed { manifest, directory: "hello".into(), status: Status::Running, schemes: Vec::new(), profiles: Vec::new() }],
        errors: Vec::new(),
    }));
    app
}

#[test]
fn open_palette_tracks_group_and_extension_changes() {
    let mut app = app();
    let mut config = app.config.clone();
    config.groups.push(crate::profile::ProfileGroup { id: "g".into(), name: "Old".into(), ..Default::default() });
    app.set_config(config.clone());
    app.run(KeyAction::CommandSelector);
    let overlay = app.overlay.as_mut().unwrap();
    let at = overlay.shown.iter().position(|&(i, _)| overlay.items[i].value == "open-group.g").unwrap();
    overlay.select(at);
    config.groups[0].name = "New group".into();
    app.set_config(config.clone());
    let overlay = app.overlay.as_ref().unwrap();
    assert_eq!(overlay.selected_value().as_deref(), Some("open-group.g"));
    for id in ["open-group.g", "group-selector.g"] {
        assert!(overlay.items.iter().any(|p| p.value == id && p.label.contains("New group")));
    }
    config.key_tables.insert("nav".into(), Default::default());
    config.palette.hidden_commands.push("group-selector.g".into());
    app.set_config(config);
    let overlay = app.overlay.as_mut().unwrap();
    assert!(overlay.items.iter().any(|p| p.value == "activate-key-table:nav"));
    assert!(overlay.items.iter().all(|p| p.value != "group-selector.g"));
    overlay.set_query("Greet");
    let snapshot = app.extensions.clone();
    app.set_extensions(Arc::new(Snapshot::default()));
    assert!(app.overlay.as_ref().unwrap().items.iter().all(|p| !p.value.starts_with("extension.")));
    app.set_extensions(snapshot);
    let overlay = app.overlay.as_ref().unwrap();
    assert_eq!(overlay.query, "Greet");
    assert_eq!(overlay.items.iter().filter(|p| p.label == "Hello: Greet").count(), 1);
}

#[test]
fn palette_lists_one_command_and_sends_active_pane_context() {
    let mut app = app();
    let picks = app.command_picks();
    let greet: Vec<_> = picks.iter().filter(|pick| pick.label == "Hello: Greet").collect();
    assert_eq!(greet.len(), 1);
    let action = KeyAction::from_id(&greet[0].value).unwrap();
    app.run(action);
    assert!(app.take_effects().iter().any(|effect| matches!(effect,
        Effect::Extension(Request::Run { extension, command, title, .. }) if extension == "hello" && command == "hello.greet" && title == "Shell")));
}

#[test]
fn contributions_follow_built_in_menu_items_with_one_separator() {
    let app = app();
    for (entries, id) in [(app.terminal_menu_entries(), "hello.greet"), (app.tab_menu_entries(0), "hello.close")] {
        assert_eq!(entries[entries.len() - 2], crate::menu::Entry::Separator);
        assert_eq!(entries.last().and_then(|entry| match entry {
            crate::menu::Entry::Item { action, .. } => Some(action.id()),
            _ => None,
        }).as_deref(), Some(format!("extension.hello:{id}").as_str()));
    }
}

#[test]
fn shortcuts_accept_manifest_defaults_and_user_rebinding() {
    let mut app = app();
    let initial = Chord::parse("Ctrl+Alt+G").unwrap();
    let custom = Chord::parse("Ctrl+Alt+J").unwrap();
    let action = KeyAction::from_id("extension.hello:hello.greet").unwrap();
    assert_eq!(app.keymap.press(initial), Outcome::Action(action.clone()));
    let mut config = app.config().clone();
    config.hotkeys.insert(action.id(), vec![custom.to_string()]);
    app.set_config(config);
    assert_eq!(app.keymap.press(initial), Outcome::None);
    assert_eq!(app.keymap.press(custom), Outcome::Action(action));
}

#[test]
fn contributions_are_withdrawn_on_disable_and_schemes_have_a_source() {
    let mut app = app();
    let mut snapshot = (*app.extensions).clone();
    snapshot.installed[0].schemes.push(toml::from_str(include_str!("../../aster-ext/test/fixtures/hello/schemes/night.toml")).unwrap());
    snapshot.installed[0].profiles.push(Profile { name: "Local tools".into(), command: "shell".into(), args: vec!["--login".into()], cwd: None, icon: None });
    app.set_extensions(Arc::new(snapshot));
    assert!(app.profile_picks().iter().any(|pick| pick.label == "Local tools" && pick.group == "Hello"));
    assert!(app.scheme_rows().iter().any(|row| row.name == "Hello Night" && row.source.as_deref() == Some("Hello") && !row.custom));
    let mut config = app.config().clone();
    config.extensions.disabled.push("hello".into());
    app.set_config(config);
    assert!(app.profile_picks().iter().all(|pick| pick.group != "Hello"));
    assert!(!app.scheme_names().contains(&"Hello Night".into()));
    assert!(app.command_picks().iter().all(|pick| pick.label != "Hello: Greet"));
    assert_eq!(app.keymap.press(Chord::parse("Ctrl+Alt+G").unwrap()), Outcome::None);
}

#[test]
fn extensions_page_searches_catalog_and_requests_the_indexed_version() {
    use crate::input::{Key, Mods};
    let mut app = app();
    app.set_viewport(1100, 700, 1.0);
    app.chrome = app.tab_chrome();
    app.run(KeyAction::Settings);
    let index = crate::settings::PAGES.iter().position(|page| *page == crate::settings::EXTENSIONS).unwrap();
    app.settings.as_mut().unwrap().show_page(index);
    app.settings_key(Key::Right, Mods::NONE);
    let mut config = app.config().clone();
    config.extensions.index_url = "https://example.test/extensions.json".into();
    app.set_config(config);
    assert!(app.take_effects().iter().any(|effect| matches!(effect,
        Effect::Extension(Request::Catalog(url)) if url == "https://example.test/extensions.json")));
    app.extension_reply(Reply::Catalog { url: "https://example.test/extensions.json".into(), result: Ok(vec![
        CatalogEntry { id: "hello".into(), name: "Hello".into(), version: "2".into(), author: "Sample".into(), description: "Greeting".into(), url: "https://example.test/hello.zip".into() },
        CatalogEntry { id: "tools".into(), name: "Tools".into(), version: "1".into(), author: "Sample".into(), description: "Utilities".into(), url: "https://example.test/tools.zip".into() },
    ]) });
    app.settings_text("greeting");
    let page = app.settings.as_ref().unwrap();
    let rows = app.extension_rows(page);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows.row(0).title, "Hello");
    let area = app.settings_geometry().unwrap().list;
    let button = page.extensions.layout(area, app.ui(), &rows).rows[0].1[0];
    app.settings_click(button.x + 1.0, button.y + 1.0);
    assert!(app.take_effects().iter().any(|effect| matches!(effect,
        Effect::Extension(Request::InstallCatalog(entry)) if entry.id == "hello" && entry.version == "2")));
}

#[test]
fn extensions_scrollbar_moves_the_extension_list() {
    use crate::input::{Event, MouseButton};

    let mut app = app();
    app.set_viewport(750, 290, 1.0);
    app.chrome = app.tab_chrome();
    app.run(KeyAction::Settings);
    let index = crate::settings::PAGES.iter().position(|page| *page == crate::settings::EXTENSIONS).unwrap();
    app.settings.as_mut().unwrap().show_page(index);
    let page = app.settings.as_ref().unwrap();
    let area = app.settings_geometry().unwrap().list;
    let layout = page.extensions.layout(area, app.ui(), &app.extension_rows(page));
    let bar = layout.scrollbar.expect("the extension list overflows at this height");
    let x = bar.track.x + bar.track.w / 2.0;
    let y = bar.track.y + 1.0;
    let bottom = bar.track.bottom() + 5.0;

    app.on_event(Event::MouseDown { x, y, button: MouseButton::Left, clicks: 1 });
    app.on_event(Event::MouseMove { x, y: bottom });
    app.on_event(Event::MouseUp { x, y: bottom, button: MouseButton::Left });
    assert_eq!(app.settings.as_ref().unwrap().extensions.scroll, layout.maximum);
}

#[test]
fn extensions_page_requires_confirmation_to_remove_an_extension() {
    let mut app = app();
    app.set_viewport(1100, 700, 1.0);
    app.chrome = app.tab_chrome();
    app.run(KeyAction::Settings);
    let index = crate::settings::PAGES.iter().position(|page| *page == crate::settings::EXTENSIONS).unwrap();
    app.settings.as_mut().unwrap().show_page(index);
    let area = app.settings_geometry().unwrap().list;
    let button = |app: &App, index: usize| {
        let page = app.settings.as_ref().unwrap();
        page.extensions.layout(area, app.ui(), &app.extension_rows(page)).rows[0].1[index]
    };
    let remove = button(&app, 1);
    app.settings_click(remove.x + 1.0, remove.y + 1.0);
    assert!(!app.take_effects().iter().any(|effect| matches!(effect, Effect::Extension(Request::Remove(_)))));
    let confirm = button(&app, 0);
    app.settings_click(confirm.x + 1.0, confirm.y + 1.0);
    assert!(app.take_effects().iter().any(|effect| matches!(effect, Effect::Extension(Request::Remove(id)) if id == "hello")));
}

#[test]
fn permission_offer_is_shared_by_two_windows() {
    let mut first = app();
    let mut second = app();
    second.offered_grants = first.offered_grants.clone();
    let mut snapshot = (*first.extensions).clone();
    snapshot.installed[0].status = Status::NeedsPermission;
    let snapshot = Arc::new(snapshot);
    first.focused = true;
    second.focused = true;
    first.set_extensions(snapshot.clone());
    second.set_extensions(snapshot);
    first.offer_extension_grant();
    second.offer_extension_grant();
    assert!(first.overlay.is_some());
    assert!(second.overlay.is_none());
}

#[test]
fn private_context_is_withheld_from_extensions_and_recent_folders() {
    let mut a = app();
    a.open_private_tab();
    let pane = a.focused_pane().unwrap();
    let p = a.panes.get_mut(&pane).unwrap();
    p.pid = Some(42);
    p.title = Some("private title".into());
    for cwd in [None, Some("private folder".to_owned())] {
        a.terminal(pane).unwrap().lock().set_cwd(cwd);
        assert!(a.reported_local_cwd().is_none());
        a.run_extension("hello".into(), "hello.greet".into());
        assert!(a.take_effects().iter().any(|e| matches!(e, Effect::Extension(Request::Run { title, cwd: None, cwd_pid: None, .. }) if title.is_empty())));
    }
}

#[test]
fn catalog_layout_only_builds_visible_rows_and_rechecks_focus_after_refresh() {
    use crate::extensions_page::Target;
    use crate::input::{Key, Mods};
    let mut app = app();
    app.config.extensions.index_url = "https://example.test/index".into();
    app.set_viewport(1100, 700, 1.0);
    app.chrome = app.tab_chrome();
    app.run(KeyAction::from_id("settings-tab.extensions").unwrap());
    app.settings_key(Key::Right, Mods::NONE);
    let url = app.config().extensions.index_url.trim().to_owned();
    let reply = |version: &str| Reply::Catalog { url: url.clone(), result: Ok((0..2000).map(|i| CatalogEntry {
        id: format!("item-{i}"), name: format!("Item {i}"), version: version.into(), author: "Sample".into(), description: "Test".into(), url: format!("https://example.test/{i}"),
    }).collect()) };
    app.extension_reply(reply("1"));
    let area = app.settings_geometry().unwrap().list;
    app.settings_text("Test");
    app.extensions_scroll(area, 20_000.0);
    let page = app.settings.as_ref().unwrap();
    let rows = app.extension_rows(page);
    let layout = page.extensions.layout(area, app.ui(), &rows);
    assert_eq!(rows.len(), 2000);
    assert!(layout.first > 1 && (2..=6).contains(&layout.rows.len()));
    let row = layout.first + 1;
    let button = layout.rows[1].1[0];
    app.settings.as_mut().unwrap().extensions.focus = Some(Target::Row(row, 0));
    app.extension_index_changed();
    app.extension_reply(reply("2"));
    app.extensions_scroll(area, 20_000.0);
    app.settings_key(Key::Enter, Mods::NONE);
    assert!(!app.take_effects().iter().any(|e| matches!(e, Effect::Extension(Request::InstallCatalog(_)))));
    app.settings_click(button.x + 1.0, button.y + 1.0);
    assert!(app.take_effects().iter().any(|e| matches!(e, Effect::Extension(Request::InstallCatalog(entry)) if entry.version == "2" && entry.id == format!("item-{row}"))));
    app.settings_text("missing");
    assert_eq!(app.extension_rows(app.settings.as_ref().unwrap()).len(), 0);
}

#[test]
fn installed_cards_are_only_built_once_for_drawing() {
    use crate::extensions_page::ROW_BUILDS;
    use crate::input::{Key, Mods};
    let mut measurements = Vec::new();
    for count in [1, 1000] {
        let mut app = app();
        let mut gfx = aster_gfx::text::Gfx::new(crate::support::Mono, 1024);
        let sample = &app.extensions.installed[0];
        let installed = (0..count).map(|i| {
            let mut item = sample.clone();
            item.manifest.id = format!("item-{i}");
            if i == 1 { item.status = Status::NeedsPermission; }
            item
        }).collect();
        app.set_extensions(Arc::new(Snapshot { installed, errors: vec![ScanError { directory: "bad".into(), error: "invalid".into() }] }));
        app.set_viewport(1100, 700, 1.0);
        app.run(KeyAction::from_id("settings-tab.extensions").unwrap());
        app.frame(&mut gfx, false);
        for confirm in [false, true] {
            let layout = |app: &App| {
                let page = app.settings.as_ref().unwrap();
                page.extensions.layout(app.settings_geometry().unwrap().list, app.ui(), &app.extension_rows(page))
            };
            if confirm {
                let remove = layout(&app).rows[0].1[1];
                app.settings_click(remove.x + 1.0, remove.y + 1.0);
                assert_eq!(layout(&app).rows[0].1.len(), 2);
            }
            let visible = layout(&app).rows.len();
            ROW_BUILDS.set(0);
            app.frame(&mut gfx, false);
            let draw = ROW_BUILDS.replace(0);
            app.extensions_key(Key::Tab, Mods::NONE);
            measurements.push((visible, draw, ROW_BUILDS.get()));
        }
    }
    assert!(measurements.iter().all(|&(visible, draw, tab)| visible == draw && tab == 0), "cards {measurements:?}");
}

#[test]
fn catalog_refresh_rejects_late_failure_for_same_url() {
    use crate::input::{Key, Mods};
    let mut app = app();
    app.config.extensions.index_url = "https://example.test/one".into();
    app.set_viewport(1100, 700, 1.0);
    app.chrome = app.tab_chrome();
    app.run(KeyAction::from_id("settings-tab.extensions").unwrap());
    app.settings_key(Key::Right, Mods::NONE);
    let url = app.config().extensions.index_url.trim().to_owned();
    for _ in 0..30 { app.extension_index_changed(); }
    let count = |app: &mut crate::app::App| app.take_effects().iter().filter(|e| matches!(e, Effect::Extension(Request::Catalog(_)))).count();
    assert_eq!(count(&mut app), 1);
    let entry = CatalogEntry { id: "one".into(), name: "One".into(), version: "2".into(), author: "Sample".into(), description: "Test".into(), url: "https://example.test/one".into() };
    app.extension_reply(Reply::Catalog { url: url.clone(), result: Ok(vec![entry]) });
    app.extension_reply(Reply::Catalog { url: url.clone(), result: Err("late".into()) });
    assert_eq!(app.extension_rows(app.settings.as_ref().unwrap()).len(), 1);
    app.extension_index_changed();
    assert_eq!(count(&mut app), 1);
    for suffix in ["two", "three"] {
        app.config.extensions.index_url = format!("https://example.test/{suffix}");
        app.extension_index_changed();
    }
    assert_eq!(count(&mut app), 0);
    app.extension_reply(Reply::Catalog { url, result: Err("old".into()) });
    assert!(app.take_effects().iter().any(|e| matches!(e, Effect::Extension(Request::Catalog(url)) if url.ends_with("/three"))));
}

#[test]
fn catalog_followup_preserves_unsaved_url_and_hidden_page() {
    use crate::input::{Key, Mods};
    for hidden in [false, true] {
        let mut a = app();
        a.config.extensions.index_url = "https://example.test/a".into();
        a.set_viewport(1100, 700, 1.0);
        a.chrome = a.tab_chrome();
        a.run(KeyAction::from_id("settings-tab.extensions").unwrap());
        a.settings_key(Key::Right, Mods::NONE);
        a.take_effects();
        for suffix in ["b", "c"] {
            a.config.extensions.index_url = format!("https://example.test/{suffix}");
            a.extension_index_changed();
        }
        let page = &mut a.settings.as_mut().unwrap().extensions;
        page.editing = true;
        page.input = "draft".into();
        if hidden { a.settings_stash = a.settings.take(); }
        a.extension_reply(Reply::Catalog { url: "https://example.test/a".into(), result: Err("old".into()) });
        if hidden { a.restore_settings_page(); }
        assert_eq!(a.take_effects().iter().filter(|e| matches!(e, Effect::Extension(Request::Catalog(url)) if url.ends_with("/c"))).count(), 1);
        a.extension_reply(Reply::Catalog { url: "https://example.test/c".into(), result: Ok(Vec::new()) });
        let page = &a.settings.as_ref().unwrap().extensions;
        assert!(page.editing);
        assert_eq!(page.input, "draft");
    }
}

#[test]
fn a_reinstalled_extension_asks_for_permissions_again() {
    let mut a = app();
    let mut snapshot = (*a.extensions).clone();
    snapshot.installed[0].status = Status::NeedsPermission;
    let snapshot = Arc::new(snapshot);
    a.set_extensions(snapshot.clone());
    assert!(a.overlay.is_some());
    a.overlay = None;
    a.set_extensions(snapshot.clone());
    assert!(a.overlay.is_none());
    a.set_extensions(Arc::new(Snapshot::default()));
    a.set_extensions(snapshot);
    assert!(a.overlay.is_some());
}

#[test]
fn a_permission_question_waits_for_the_layer_above_and_for_a_pause() {
    use crate::input::{Key, Mods};
    let mut a = app();
    let mut snapshot = (*a.extensions).clone();
    snapshot.installed[0].status = Status::NeedsPermission;
    let asked = |a: &App| a.overlay.as_ref().is_some_and(|o| o.kind == crate::overlay::OverlayKind::ExtensionPermissions);
    a.open_overview();
    a.set_extensions(Arc::new(snapshot));
    assert!(a.overlay.is_none());
    crate::support::press(&mut a, Key::Escape, Mods::NONE);
    assert!(asked(&a));
    a.take_effects();
    crate::support::press(&mut a, Key::Enter, Mods::NONE);
    assert!(asked(&a));
    assert!(!a.take_effects().iter().any(|e| matches!(e, Effect::Extension(Request::Permissions(..)))));
    crate::support::settle(&mut a);
    crate::support::press(&mut a, Key::Enter, Mods::NONE);
    assert!(a.overlay.is_none());
}
