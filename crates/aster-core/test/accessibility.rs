use super::*;
use crate::input::{Event, Key, Mods};
use std::sync::Arc;

#[test]
fn announcements_join_completed_lines_throttle_and_discard_background_output() {
    let profile = crate::profile::Profile::new("local:a", "A", "shell", &[]);
    let mut config = crate::config::Config::default();
    config.accessibility.announce_output = true;
    let mut app = App::new(config, vec![profile.clone()], true, None, Arc::new(|| {}));
    app.open_default_tab();
    let now = app.clock();
    let old = app.focused_terminal().unwrap().clone();
    old.lock().feed("first\r\nвторая\r\n".as_bytes());
    app.update_announcer(now);
    app.update_announcer(now + std::time::Duration::from_millis(499));
    assert!(app.announcer.latest.is_none());
    app.update_announcer(now + std::time::Duration::from_millis(500));
    assert_eq!(app.announcer.latest.as_ref().unwrap().2, "first\nвторая");
    app.open_tab(profile);
    old.lock().feed(b"background\r\n");
    assert!(!old.lock().has_announcement());
    let current = app.focused_terminal().unwrap().clone();
    current.lock().feed(format!("{}\r\n", "界".repeat(550)).as_bytes());
    app.update_announcer(now + std::time::Duration::from_secs(1));
    app.update_announcer(now + std::time::Duration::from_millis(1500));
    assert_eq!(app.announcer.latest.as_ref().unwrap().2.chars().count(), 500);
}

#[test]
fn accessible_document_covers_history_and_maps_offscreen_unicode_to_cells() {
    let mut term = Terminal::new(aster_vt::Size::new(20, 3), Default::default(), Arc::new(|_| {}));
    term.feed("one\r\n界e\u{301}\r\nthree\r\nfour\r\nfive".as_bytes());
    let bounds = Rect::new(0.0, 0.0, 160.0, 48.0);
    let metrics = Metrics { w: 8.0, h: 16.0, baseline: 12.0, px: 12.0 };
    let projection = Projection::new(&term, bounds, metrics, 4..7, None);
    assert_eq!(projection.text.value, "one\n界e\u{301}\nthree\nfour\nfive");
    assert_eq!(projection.positions, [(1, 0), (1, 2)]);
    for index in 5..7 {
        assert_eq!(Projection::new(&term, bounds, metrics, index..index + 1, None).positions, [(1, 2)]);
    }
    assert_eq!(projection.first, -2);
    assert_eq!(projection.text.lines[1].bounds.h, 0.0);
    assert_eq!(projection.text.lines[2].bounds.y, 0.0);
    for _ in 0..10_010 { term.feed(b"\r\nrow"); }
    let recent = Projection::new(&term, bounds, metrics, 0..0, None);
    assert!(recent.text.lines.len() <= 10_000);
    assert!(recent.positions.is_empty());
    assert!(recent.text.value.ends_with("row"));
}

#[test]
fn projected_document_reuses_unchanged_text_and_throttles_only_output() {
    let source = Arc::new(aster_vt::FairMutex::new(Terminal::new(aster_vt::Size::new(12, 3), Default::default(), Arc::new(|_| {}))));
    let now = std::time::Instant::now();
    let mut cache = DocumentCache::default();
    let bounds = Rect::new(0.0, 0.0, 120.0, 48.0);
    let metrics = Metrics { w: 10.0, h: 16.0, px: 12.0, baseline: 12.0 };
    let original = cache.document(&source, bounds, metrics, now);
    source.lock().feed(b"new");
    assert!(Arc::ptr_eq(&original.0, &cache.document(&source, bounds, metrics, now).0));
    let due = cache.due.unwrap();
    let updated = cache.document(&source, bounds, metrics, due);
    assert!(updated.value.starts_with("new"));
    assert!(Arc::ptr_eq(&updated.0, &cache.document(&source, bounds, metrics, due).0));
    source.lock().resize(aster_vt::Size::new(10, 4));
    assert!(!Arc::ptr_eq(&updated.0, &cache.document(&source, bounds, metrics, due).0));
}


#[test]
fn one_announcement_is_delivered_once_across_focus_changes() {
    let mut last = None;
    let mut tree = Tree { focus: Some(5), announcement: Some((4, 5, "ready".into())), ..Default::default() };
    assert_eq!(tree.fresh_announcement(&mut last), Some((5, "ready")));
    tree.focus = None;
    assert_eq!(tree.fresh_announcement(&mut last), None);
    tree.focus = Some(5);
    assert_eq!(tree.fresh_announcement(&mut last), None);
    tree.announcement = Some((5, 5, "again".into()));
    assert_eq!(tree.fresh_announcement(&mut last), Some((5, "again")));
}

#[test]
fn scrolling_reuses_only_unchanged_unselected_history_and_keeps_offsets_visible() {
    let source = Arc::new(aster_vt::FairMutex::new(Terminal::new(aster_vt::Size::new(12, 4), Default::default(), Arc::new(|_| {}))));
    let mut cache = DocumentCache::default();
    let bounds = Rect::new(0.0, 0.0, 120.0, 64.0);
    let metrics = Metrics { w: 10.0, h: 16.0, px: 12.0, baseline: 12.0 };
    source.lock().feed("界e\u{301} 123456789\r\n\r\n".repeat(4000).as_bytes());
    let mut now = std::time::Instant::now();
    for step in [0, 1, 1, 3000, 9000, -1, -5000, -9000, 2, 1] {
        if step == 2 { source.lock().feed(b"updated"); }
        source.lock().scroll(aster_vt::Scroll::Delta(step));
        now += std::time::Duration::from_secs(1);
        let document = cache.document(&source, bounds, metrics, now);
        let exact = Projection::new(&source.lock(), bounds, metrics, 0..0, None);
        assert_eq!(*document, exact.text);
        let snapshot = cache.cached.as_ref().unwrap();
        let vt = source.lock();
        for range in [0..1, 2..13, 101..140, 120..120] {
            let expected = Projection::new(&vt, bounds, metrics, range.clone(), None);
            assert_eq!(snapshot.selection(&vt, range.start, range.end), expected.positions);
        }
        assert!(document.lines.iter().filter(|line| line.bounds.h == 0.0).all(|line| line.offsets.capacity() == 0));
    }
    source.lock().feed(b"\x1b[?1049hnew");
    let new = cache.document(&source, bounds, metrics, now + std::time::Duration::from_secs(1));
    assert!(!new.value.contains('界'));
}

thread_local! { pub(super) static BUFFER_PASSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

#[test]
fn live_selection_reuses_history_only_while_unselected_and_unchanged() {
    let source = Arc::new(aster_vt::FairMutex::new(Terminal::new(aster_vt::Size::new(12, 4), Default::default(), Arc::new(|_| {}))));
    let mut cache = DocumentCache::default();
    let bounds = Rect::new(0.0, 0.0, 120.0, 64.0);
    let metrics = Metrics { w: 10.0, h: 16.0, px: 12.0, baseline: 12.0 };
    source.lock().feed("界e\u{301} 1234  \r\n\r\n".repeat(80).as_bytes());
    let mut now = std::time::Instant::now();
    for (first, last, scroll, output) in [(1, 2, 0, false), (2, 3, 0, false), (-2, 1, 0, false), (-4, -3, 2, false), (1, 2, -2, true)] {
        let point = |line, col| aster_vt::Point::new(aster_vt::Line(line), aster_vt::Column(col));
        {
            let mut term = source.lock();
            if output { term.feed(b"update\r\n"); }
            term.scroll(if scroll < 0 { aster_vt::Scroll::Bottom } else { aster_vt::Scroll::Delta(scroll) });
            term.start_selection(SelectionType::Simple, point(first, 1), Side::Left);
            term.update_selection(point(last, 9), Side::Right);
        }
        now += std::time::Duration::from_secs(1);
        let document = cache.document(&source, bounds, metrics, now);
        let exact = Projection::new(&source.lock(), bounds, metrics, 0..0, None);
        assert_eq!(*document, exact.text);
        assert_eq!(cache.cached.as_ref().unwrap().history_selected, first < 0);
    }
}

#[test]
fn document_reads_contiguous_uncached_rows_once() {
    let mut term = Terminal::new(aster_vt::Size::new(20, 3), aster_vt::Options { scrollback: 12000, ..Default::default() }, Arc::new(|_| {}));
    term.feed("one\r\n\r\n界e\u{301}\r\n".repeat(4000).as_bytes());
    let bounds = Rect::new(0.0, 0.0, 160.0, 48.0);
    let metrics = Metrics { w: 8.0, h: 16.0, baseline: 12.0, px: 12.0 };
    let mut passes = Vec::new();
    for select in [false, true] {
        if select {
            let at = aster_vt::Point::new(aster_vt::Line(1), aster_vt::Column(0));
            term.start_selection(SelectionType::Simple, at, Side::Left);
            term.update_selection(at, Side::Right);
        }
        BUFFER_PASSES.set(0);
        let projection = Projection::new(&term, bounds, metrics, 0..5, None);
        assert_eq!(projection.text.lines.len(), 10_000);
        assert!(projection.text.value.contains("one\n\n界"));
        passes.push(BUFFER_PASSES.get());
    }
    assert_eq!(passes, [1, 1]);
}

fn surface() -> (App, aster_gfx::text::Gfx<crate::support::Mono>) {
    let (mut app, gfx) = crate::support::first_frame();
    app.on_event(Event::Focus(true));
    app.take_effects();
    (app, gfx)
}

fn focused(app: &mut App) -> Node {
    let tree = app.accessibility_tree();
    tree.node(tree.focus.expect("focus")).expect("focused node").clone()
}

fn named(app: &mut App, name: &str) -> Node {
    app.accessibility_tree().nodes.into_iter().rfind(|node| node.name == name).unwrap_or_else(|| panic!("no node named {name}"))
}

#[test]
fn menu_items_follow_the_keyboard_and_run_the_clicked_command() {
    let (mut app, mut gfx) = surface();
    app.open_terminal_menu(100.0, 100.0);
    app.frame(&mut gfx, false);
    let tree = app.accessibility_tree();
    let geo = app.menu_geometry().unwrap();
    let items: Vec<_> = tree.nodes.iter().filter(|node| node.role == Role::MenuItem).collect();
    assert_eq!(items.len(), geo.rows.len());
    for (item, (i, rect)) in items.iter().zip(&geo.rows) {
        let menu = app.menu.as_ref().unwrap();
        assert_eq!((item.name.as_str(), item.invokable, item.bounds), (menu.entries[*i].shown_label(), menu.enabled(*i), *rect));
    }
    let copy = named(&mut app, "Copy");
    assert!(!copy.invokable && copy.control().disabled);
    app.on_event(Event::Accessibility(Action::Invoke(copy.id)));
    assert!(app.menu_open());
    crate::support::press(&mut app, Key::Down, Mods::NONE);
    let item = focused(&mut app);
    assert_eq!((item.role, item.name.as_str()), (Role::MenuItem, "Paste"));
    let split = named(&mut app, "Split to the right");
    app.on_event(Event::Accessibility(Action::SelectItem(split.id)));
    assert_eq!(focused(&mut app).id, split.id);
    app.on_event(Event::Accessibility(Action::Invoke(split.id)));
    assert!(!app.menu_open());
    assert_eq!(app.tabs[0].root.panes().len(), 2);
}

#[test]
fn the_close_question_is_answered_through_its_buttons() {
    for (label, closed) in [("Cancel", false), ("Close", true)] {
        let (mut app, _) = surface();
        let pane = app.focused_pane().unwrap();
        app.confirm_programs(crate::close::CloseTarget::Pane(pane), vec!["job".into()]);
        crate::support::settle(&mut app);
        let first = focused(&mut app);
        assert_eq!((first.role, first.name.as_str()), (Role::Button, "Close"));
        assert_eq!(app.accessibility_tree().node(first.parent.unwrap()).unwrap().control().description, "job");
        let cancel = named(&mut app, "Cancel");
        app.on_event(Event::Accessibility(Action::Focus(cancel.id)));
        assert_eq!(focused(&mut app).id, cancel.id);
        let button = named(&mut app, label);
        app.on_event(Event::Accessibility(Action::Invoke(button.id)));
        assert!(app.close_confirm().is_none());
        assert_eq!(app.panes.contains_key(&pane), !closed);
    }
}

#[test]
fn a_prompt_that_just_appeared_ignores_accessible_actions() {
    let (mut app, _) = surface();
    let pane = app.focused_pane().unwrap();
    app.ask_paste_for("one\ntwo".into(), crate::paste::PasteReason::Multiline, vec![pane], false);
    let paste = named(&mut app, "Paste");
    app.on_event(Event::Accessibility(Action::Invoke(paste.id)));
    assert!(app.paste_confirm().is_some());
    crate::support::settle(&mut app);
    app.on_event(Event::Accessibility(Action::Invoke(paste.id)));
    assert!(app.paste_confirm().is_none());
    assert!(app.take_effects().iter().any(|effect| matches!(effect, crate::app::Effect::Write { .. })));
}

#[test]
fn renaming_reports_the_field_with_its_caret_and_selection() {
    for (command, name) in [(crate::keymap::Action::RenameTab, "Rename tab"), (crate::keymap::Action::RenamePane, "Rename pane")] {
        let (mut app, mut gfx) = surface();
        app.set_primary_selection_enabled(true);
        app.run(command);
        crate::support::press(&mut app, Key::Backspace, Mods { ctrl: true, ..Mods::NONE });
        crate::support::typed(&mut app, "días");
        app.frame(&mut gfx, false);
        let field = focused(&mut app);
        assert_eq!((field.role, field.name.as_str()), (Role::Edit, name));
        let text = field.text.unwrap();
        assert_eq!((text.value.as_str(), text.caret, text.selection), ("días", Some(4), None));
        crate::support::press(&mut app, Key::Left, Mods { shift: true, ..Mods::NONE });
        crate::support::press(&mut app, Key::Left, Mods { shift: true, ..Mods::NONE });
        let text = focused(&mut app).text.unwrap();
        assert_eq!((text.caret, text.selection), (Some(2), Some((2, 4))));
    }
}

const SECRET: &str = "пароль hunter2";

fn assert_hidden(app: &mut App, surface: &str) {
    let tree = app.accessibility_tree();
    assert!(!format!("{tree:?}").contains(SECRET), "{surface} exposes its secret");
    let field = tree.focus.and_then(|id| tree.node(id)).unwrap_or_else(|| panic!("{surface} has no focus"));
    assert!(field.control().protected, "{surface} does not mark its field as protected");
    assert_eq!(field.text.as_ref().unwrap().value, "•".repeat(SECRET.chars().count()), "{surface}");
}

#[test]
fn secrets_never_enter_the_tree() {
    use crate::vault_settings::{AfterUnlock, DialogKind};
    let entry = || crate::settings::VaultEntry { kind: aster_vault::SecretKind::Other, key: "sudo:host".into(), label: "sudo:host".into() };
    type Prompt = (&'static str, fn(&mut App));
    let prompts: [Prompt; 2] = [("startup", App::prompt_config_unlock), ("access", |app| app.prompt_vault_access(None))];
    for (name, open) in prompts {
        let (mut app, _) = surface();
        open(&mut app);
        crate::support::settle(&mut app);
        crate::support::typed(&mut app, SECRET);
        assert_hidden(&mut app, name);
        let show = named(&mut app, "Show value");
        app.on_event(Event::Accessibility(Action::Invoke(show.id)));
        let dialog = app.vault_prompt.as_ref().unwrap();
        assert!(dialog.revealed && dialog.display(0) == SECRET);
        assert_hidden(&mut app, name);
    }
    for kind in [
        DialogKind::Create, DialogKind::Unlock(AfterUnlock::Close), DialogKind::Change, DialogKind::Protect(true), DialogKind::Protect(false), DialogKind::Authorize,
        DialogKind::SyncToken("https://example.test".into()), DialogKind::Replace(entry()), DialogKind::Rename(entry()), DialogKind::Show(entry()),
        DialogKind::Export(entry()), DialogKind::Delete(entry()), DialogKind::Import, DialogKind::Erase { encrypted: true },
    ] {
        let name = kind.title();
        let (mut app, mut gfx) = surface();
        app.config.vault.remember_minutes = 0;
        app.run(crate::keymap::Action::Settings);
        app.frame(&mut gfx, false);
        app.open_vault_dialog(kind);
        let fields = app.settings.as_ref().unwrap().vault_dialog.as_ref().unwrap().field_count();
        for i in 0..fields {
            app.settings.as_mut().unwrap().vault_dialog.as_mut().unwrap().focus = i;
            if app.settings.as_ref().unwrap().vault_dialog.as_ref().unwrap().masked(i) {
                crate::support::typed(&mut app, SECRET);
                assert_hidden(&mut app, name);
            }
        }
        let dialog = app.settings.as_mut().unwrap().vault_dialog.as_mut().unwrap();
        assert!(dialog.masked(fields - 1), "{name}");
        dialog.revealed = true;
        assert_eq!(dialog.display(fields - 1), SECRET);
        assert_hidden(&mut app, name);
        app.settings.as_mut().unwrap().vault_dialog.as_mut().unwrap().value = Some(SECRET.into());
        assert!(!format!("{:?}", app.accessibility_tree()).contains(SECRET), "{name} exposes the stored value");
    }
    let (mut app, _) = surface();
    challenge(&mut app);
    crate::support::typed(&mut app, SECRET);
    assert_hidden(&mut app, "authentication");
}

fn challenge(app: &mut App) -> PaneId {
    use aster_proto::ssh::{InteractiveChallenge, InteractivePrompt, SshEvent};
    let pane = app.focused_pane().unwrap();
    app.ssh_event(pane, SshEvent::Challenge(InteractiveChallenge {
        id: 5, name: "Sign in".into(), instructions: "Open https://example.test/device first".into(),
        prompts: vec![InteractivePrompt { label: "Password".into(), echo: false }, InteractivePrompt { label: "Name".into(), echo: true }], remember: Some(0),
    }));
    crate::support::settle(app);
    pane
}

#[test]
fn authentication_is_completed_through_its_nodes() {
    use crate::app::Effect;
    let (mut app, _) = surface();
    challenge(&mut app);
    crate::support::typed(&mut app, "one");
    let dialog = named(&mut app, "SSH authentication");
    assert_eq!(dialog.control().description, "Sign in\nOpen\nfirst");
    let name = named(&mut app, "Name");
    assert_eq!((name.role, name.control().protected), (Role::Edit, false));
    app.on_event(Event::Accessibility(Action::Focus(name.id)));
    crate::support::typed(&mut app, "ann");
    let field = focused(&mut app);
    assert_eq!((field.id, field.text.as_ref().unwrap().value.as_str()), (name.id, "ann"));
    let link = named(&mut app, "https://example.test/device");
    app.on_event(Event::Accessibility(Action::Focus(link.id)));
    assert_eq!(focused(&mut app).id, link.id);
    app.on_event(Event::Accessibility(Action::Invoke(link.id)));
    assert!(app.take_effects().iter().any(|effect| matches!(effect, Effect::Open(url) if url == "https://example.test/device")));
    let remember = named(&mut app, "Remember password");
    assert_eq!((remember.role, remember.control().checked), (Role::CheckBox, Some(false)));
    app.on_event(Event::Accessibility(Action::Toggle(remember.id)));
    assert_eq!(named(&mut app, "Remember password").control().checked, Some(true));
    app.on_event(Event::Accessibility(Action::Focus(remember.id)));
    assert_eq!(focused(&mut app).id, remember.id);
    let submit = named(&mut app, "Continue");
    app.on_event(Event::Accessibility(Action::Invoke(submit.id)));
    let answer = app.take_effects().into_iter().find_map(|effect| if let Effect::SshInteractive { answer, .. } = effect { Some(answer) } else { None }).unwrap();
    assert_eq!((answer.answers, answer.remember), (Some(vec!["one".to_owned(), "ann".to_owned()]), true));
    assert_eq!(named(&mut app, "SSH authentication").control().description, "Waiting for the SSH server…");
}

#[test]
fn a_host_key_is_read_and_answered_through_its_nodes() {
    use aster_proto::ssh::{HostKeyDecision, HostKeyPrompt, SshEvent};
    let (mut app, _) = surface();
    let pane = app.focused_pane().unwrap();
    app.ssh_event(pane, SshEvent::HostKey(HostKeyPrompt {
        id: 7, host: "me@box".into(), algorithm: "ssh-ed25519".into(), fingerprint: "SHA256:abc".into(), known_hosts: "known_hosts".into(), changed_line: Some(3), other_key: None,
    }));
    crate::support::settle(&mut app);
    let first = focused(&mut app);
    assert_eq!((first.role, first.name.as_str()), (Role::Button, "Cancel"));
    let dialog = app.accessibility_tree().node(first.parent.unwrap()).unwrap().clone();
    assert_eq!(dialog.name, "Host key changed");
    assert!(["me@box", "SHA256:abc", "line 3"].iter().all(|part| dialog.control().description.contains(part)));
    let once = named(&mut app, "Connect once");
    app.on_event(Event::Accessibility(Action::Focus(once.id)));
    assert_eq!(focused(&mut app).id, once.id);
    assert!(app.ssh_host_keys.contains_key(&pane));
    app.on_event(Event::Accessibility(Action::Invoke(once.id)));
    assert!(app.take_effects().iter().any(|effect| matches!(effect, crate::app::Effect::SshHostKey { answer, .. } if answer.decision == HostKeyDecision::Once)));
}

#[test]
fn a_paste_question_describes_only_the_lines_it_shows() {
    let (mut app, _) = surface();
    let pane = app.focused_pane().unwrap();
    let text = (0..400).map(|line| format!("line {line}")).collect::<Vec<_>>().join("\n");
    app.ask_paste_for(text, crate::paste::PasteReason::Multiline, vec![pane], false);
    let geo = app.paste_geometry().unwrap();
    let dialog = app.accessibility_tree().nodes.into_iter().find(|node| node.role == Role::Dialog).unwrap();
    let lines: Vec<_> = dialog.control().description.lines().collect();
    let first = usize::from(geo.details.is_some());
    assert_eq!(lines.len(), first + geo.lines + 1);
    assert_eq!((lines[first], lines[first + geo.lines - 1]), ("line 0", format!("line {}", geo.lines - 1).as_str()));
    assert_eq!(*lines.last().unwrap(), format!("and {} more", geo.remaining));
}

#[test]
fn vault_actions_and_status_are_reported_and_run() {
    let (mut app, mut gfx) = surface();
    app.run(crate::keymap::Action::Settings);
    app.frame(&mut gfx, false);
    app.settings.as_mut().unwrap().vault.unlocked = true;
    app.open_vault_dialog(crate::vault_settings::DialogKind::Manage);
    let change = named(&mut app, "Change the master passphrase");
    assert_eq!(change.role, Role::Button);
    app.on_event(Event::Accessibility(Action::Focus(change.id)));
    assert_eq!(focused(&mut app).id, change.id);
    app.on_event(Event::Accessibility(Action::Invoke(change.id)));
    let field = focused(&mut app);
    assert_eq!((field.name.as_str(), field.control().protected), ("Current passphrase", true));
    app.settings.as_mut().unwrap().vault_dialog.as_mut().unwrap().waiting = true;
    let dialog = focused(&mut app);
    assert_eq!((dialog.role, dialog.control().description.as_str()), (Role::Dialog, "Please wait…"));
    let save = named(&mut app, "Save");
    assert!(save.control().disabled && !save.invokable);
    let close = named(&mut app, "Close");
    app.on_event(Event::Accessibility(Action::Invoke(close.id)));
    assert!(app.settings.as_ref().unwrap().vault_dialog.is_none());
}

fn settings_page(name: &str) -> (App, aster_gfx::text::Gfx<crate::support::Mono>) {
    let (mut app, mut gfx) = surface();
    app.run(crate::keymap::Action::Settings);
    app.show_settings_page(crate::settings::PAGES.iter().position(|page| *page == name).unwrap());
    app.frame(&mut gfx, false);
    (app, gfx)
}

fn setting_node(app: &mut App, key: &str) -> Node {
    let name = t(crate::settings::SETTINGS.iter().find(|setting| setting.key == key).unwrap().label);
    let page = app.settings.as_ref().unwrap();
    let n = page.shown.iter().position(|item| crate::settings::SETTINGS.get(*item).is_some_and(|setting| setting.key == key)).unwrap();
    app.settings.as_mut().unwrap().selected = n;
    app.reveal_selected();
    named(app, name)
}

#[test]
fn every_settings_page_lists_exactly_the_rows_it_shows() {
    for name in crate::settings::PAGES {
        let (mut app, _) = settings_page(name);
        let tree = app.accessibility_tree();
        let mut ids: Vec<_> = tree.nodes.iter().map(|node| node.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), tree.nodes.len(), "{name}");
        assert!(tree.nodes.iter().all(|node| node.parent.is_none_or(|parent| tree.node(parent).is_some())), "{name}");
        assert!(tree.nodes.iter().filter(|node| node.parent.is_some()).all(|node| !node.name.is_empty()), "{name}");
        let geo = app.presented_settings().unwrap();
        let pages: Vec<_> = tree.nodes.iter().filter(|node| node.role == Role::ListItem && crate::settings::PAGES.iter().any(|page| t(page) == node.name)).collect();
        assert_eq!(pages.iter().map(|node| node.bounds).collect::<Vec<_>>(), geo.pages, "{name}");
        assert_eq!(pages.iter().filter(|node| node.selected).map(|node| node.name.as_str()).collect::<Vec<_>>(), [t(name)]);
        if [crate::settings::EXTENSIONS, crate::settings::CONFIG_FILE].contains(&name) { continue; }
        let rows = tree.nodes.iter().find(|node| matches!(node.role, Role::Group | Role::List) && node.bounds == geo.list).unwrap();
        let listed: Vec<_> = tree.nodes.iter().filter(|node| node.parent == Some(rows.id)).map(|node| node.bounds).collect();
        let shown: Vec<_> = geo.rows.iter().map(|row| clipped(row.rect, geo.list)).filter(|rect| rect.w > 0.0 && rect.h > 0.0).collect();
        assert!(!shown.is_empty(), "{name}");
        assert_eq!(listed, shown, "{name}");
    }
}

#[test]
fn a_setting_switches_through_its_node_as_through_a_click() {
    let key = "terminal.copy-on-select";
    let on = |app: &App| crate::settings::get(&app.config, key).unwrap().as_bool();
    let (mut app, _) = settings_page("Clipboard and mouse");
    let node = setting_node(&mut app, key);
    let before = on(&app);
    assert_eq!((node.role, node.control().checked), (Role::CheckBox, before));
    app.on_event(Event::Accessibility(Action::Toggle(node.id)));
    let toggled = on(&app);
    assert_ne!(toggled, before);
    let focus = focused(&mut app);
    assert_eq!((focus.id, focus.control().checked), (node.id, toggled));
    app.settings_click(focus.bounds.x + focus.bounds.w / 2.0, focus.bounds.y + focus.bounds.h / 2.0);
    assert_eq!(on(&app), before);
}

#[test]
fn a_choice_opens_moves_and_closes_through_its_nodes() {
    let (mut app, mut gfx) = settings_page("Appearance");
    let node = setting_node(&mut app, "terminal.cursor");
    let value = |app: &mut App| app.accessibility_tree().node(node.id).unwrap().clone();
    assert_eq!((node.role, node.control().expanded, node.control().settable), (Role::ComboBox, Some(false), false));
    app.on_event(Event::Accessibility(Action::Expand(node.id, true)));
    app.frame(&mut gfx, false);
    assert_eq!(value(&mut app).control().expanded, Some(true));
    let geo = app.presented_settings().unwrap();
    let choices: Vec<_> = {
        let tree = app.accessibility_tree();
        let focus = tree.node(tree.focus.unwrap()).unwrap().clone();
        assert!(focus.role == Role::ListItem && focus.selected);
        tree.nodes.iter().filter(|item| item.parent == focus.parent).cloned().collect()
    };
    assert_eq!(choices.iter().map(|item| item.bounds).collect::<Vec<_>>(), geo.suggestions.iter().map(|item| item.1).collect::<Vec<_>>());
    let other = choices.iter().find(|item| !item.selected).unwrap();
    app.on_event(Event::Accessibility(Action::Focus(other.id)));
    assert_eq!(focused(&mut app).id, other.id);
    assert_ne!(value(&mut app).text.unwrap().value, other.name);
    app.on_event(Event::Accessibility(Action::Expand(node.id, false)));
    assert_eq!(value(&mut app).control().expanded, Some(false));
    app.on_event(Event::Accessibility(Action::Expand(node.id, true)));
    app.on_event(Event::Accessibility(Action::SelectItem(other.id)));
    let chosen = value(&mut app);
    assert_eq!((chosen.text.as_ref().unwrap().value.as_str(), chosen.control().expanded), (other.name.as_str(), Some(false)));
    assert_eq!(focused(&mut app).id, node.id);
}

#[test]
fn a_value_is_written_as_if_it_was_typed() {
    let (mut app, _) = settings_page("Appearance");
    let node = setting_node(&mut app, "terminal.font-size");
    assert!(node.control().settable);
    app.on_event(Event::Accessibility(Action::SetValue(node.id, "17".into())));
    assert_eq!(app.config.terminal.font_size, 17.0);
    assert_eq!(app.accessibility_tree().node(node.id).unwrap().text.as_ref().unwrap().value, "17");
    app.on_event(Event::Accessibility(Action::SetValue(node.id, "wide".into())));
    assert_eq!(app.config.terminal.font_size, 17.0);
    let cursor = setting_node(&mut app, "terminal.cursor");
    let before = app.config.to_text();
    app.on_event(Event::Accessibility(Action::SetValue(cursor.id, "Bar".into())));
    app.on_event(Event::Accessibility(Action::Toggle(cursor.id)));
    assert_eq!(app.config.to_text(), before);
}

#[test]
fn settings_are_searched_and_paged_through_nodes() {
    let (mut app, mut gfx) = settings_page("Terminal");
    let search = focused(&mut app);
    assert_eq!((search.role, search.name.as_str()), (Role::Edit, "Search settings"));
    for query in ["cursor", "font"] {
        app.on_event(Event::Accessibility(Action::SetValue(search.id, query.into())));
        assert_eq!(app.settings.as_ref().unwrap().query, query);
    }
    let clear = named(&mut app, "Clear");
    app.on_event(Event::Accessibility(Action::Invoke(clear.id)));
    assert!(app.settings.as_ref().unwrap().query.is_empty());
    let link = |app: &mut App| app.accessibility_tree().nodes.into_iter().find(|node| node.role == Role::ListItem && node.name == "Window").unwrap();
    let page = link(&mut app);
    app.on_event(Event::Accessibility(Action::SelectItem(page.id)));
    app.frame(&mut gfx, false);
    assert!(!page.selected && link(&mut app).selected);
}

#[test]
fn a_pending_scheme_deletion_is_not_confirmed_by_another_row() {
    let (mut app, _) = settings_page("Color scheme");
    let list = app.presented_settings().unwrap().list;
    let tree = app.accessibility_tree();
    let rows = tree.nodes.iter().find(|node| node.role == Role::List && node.bounds == list).unwrap().id;
    let row = tree.nodes.iter().find(|node| node.parent == Some(rows) && !node.selected).unwrap().clone();
    app.settings.as_mut().unwrap().deleting_scheme = Some("Mine".into());
    let before = app.config.to_text();
    app.on_event(Event::Accessibility(Action::Invoke(row.id)));
    assert_eq!(app.settings.as_ref().unwrap().deleting_scheme.as_deref(), Some("Mine"));
    assert_eq!(app.config.to_text(), before);
    app.settings.as_mut().unwrap().deleting_scheme = None;
    app.on_event(Event::Accessibility(Action::Invoke(row.id)));
    assert_ne!(app.config.to_text(), before);
}

#[test]
fn notices_are_read_and_answered_through_their_nodes() {
    let (mut app, mut gfx) = surface();
    app.on_event(Event::Focus(true));
    app.set_config_status(crate::config_notice::ConfigStatus::Unsaved("disk is full".into()));
    let release = crate::update::Release { version: "9.9.9".into(), notes: "- Faster".into(), url: String::new(), signature: String::new() };
    app.on_update(crate::update::UpdateEvent::Checked { manual: false, found: Ok(Some(release)) });
    app.frame(&mut gfx, true);
    let notice = named(&mut app, "Settings were not saved");
    assert_eq!((notice.role, notice.control().description.as_str()), (Role::Dialog, "disk is full"));
    assert_eq!(named(&mut app, "Aster 9.9.9 is available").role, Role::Dialog);
    assert_eq!(focused(&mut app).role, Role::Terminal);
    app.run(crate::keymap::Action::UpdateNotice);
    assert_eq!(focused(&mut app).name, "Install and restart");
    let retry = named(&mut app, "Retry");
    assert_eq!((retry.role, retry.parent), (Role::Button, Some(notice.id)));
    app.perform_accessibility(Action::Focus(retry.id));
    assert_eq!(focused(&mut app).id, retry.id);
    let notes = named(&mut app, "What's new").id;
    app.perform_accessibility(Action::Invoke(notes));
    assert!(named(&mut app, "Aster 9.9.9 is available").control().description.contains("Faster"));
    let open = named(&mut app, "Open the config file").id;
    app.perform_accessibility(Action::Invoke(open));
    assert!(app.settings.is_some() && app.shown_config_notice().is_none());
    app.frame(&mut gfx, true);
    let later = named(&mut app, "Later").id;
    app.perform_accessibility(Action::Invoke(later));
    assert!(app.update_notice().is_none());
}
