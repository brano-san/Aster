use super::*;
use crate::config::Config;
use crate::input::{Event, Key, Mods};
use crate::keymap::Action;
use crate::overlay::OverlayKind;
use std::sync::Arc;

fn app() -> (App, PaneId) {
    let mut a = App::new(Config::default(), vec![Profile::new("local:a", "A", "a.exe", &[])], true, None, Arc::new(|| {}));
    a.set_viewport(1000, 700, 1.0);
    a.open_default_tab();
    a.chrome = a.tab_chrome();
    let pane = a.focused_pane().unwrap();
    a.panes.get_mut(&pane).unwrap().pending = None;
    a.terminal(pane).unwrap().lock().feed(b"\x1b]133;A\x07$ \x1b]133;B\x07make test\r\n\x1b]133;C\x07ok 1\r\nok 2\r\n\x1b]133;D;3\x07\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n\x1b]133;C\x07a b\r\n\x1b]133;D;0\x07\x1b]133;A\x07$ ");
    a.take_effects();
    (a, pane)
}

fn ids(a: &App, pane: PaneId) -> Vec<u64> {
    a.terminal(pane).unwrap().lock().command_history().into_iter().map(|e| e.id).collect()
}

#[test]
fn command_in_split_keeps_the_shell_and_omits_transient_output_on_restore() {
    let (mut a, source) = app();
    let command = ids(&a, source).into_iter().min().unwrap();
    a.open_command_view(source, &command.to_string(), true);
    let viewer = a.focused_pane().unwrap();
    assert_eq!(a.tabs.len(), 1);
    assert_eq!(a.tabs[0].root.panes(), [source, viewer]);
    assert!(a.terminal(viewer).unwrap().lock().buffer_text().contains("ok 2"));
    a.write(viewer, b"x".to_vec());
    assert!(a.take_effects().iter().all(|effect| !matches!(effect, Effect::Write { .. })));
    assert!(matches!(a.snapshot().tabs[0].root, crate::session::NodeState::Pane(_)));
}

#[test]
fn file_split_preserves_focus_and_rereads_into_the_same_leaf() {
    use crate::file_viewer::{Document, Source};
    let (mut a, source) = app();
    let path = std::path::PathBuf::from("sample.md");
    a.file_view_loaded(Source::Local(path.clone()), Ok(Arc::new(Document::from_text("old".into(), true))), None, None);
    let viewer = a.focused_pane().unwrap();
    a.run(Action::OpenOutputInSplit);
    assert_eq!(a.tabs[0].root.panes(), [source, viewer]);
    let state = a.snapshot();
    let json = serde_json::to_string(&state).unwrap();
    assert!(json.contains("sample.md") && !json.contains("old"));
    let (mut restored, _) = app();
    restored.tabs.clear();
    assert!(restored.restore(&serde_json::from_str(&json).unwrap()));
    let id = restored.focused_pane().unwrap();
    assert!(restored.take_effects().iter().any(|e| matches!(e, Effect::ViewFile { path: p, target: Some(i) } if p == &path && *i == id)));
    restored.file_view_loaded(Source::Local(path), Ok(Arc::new(Document::from_text("new".into(), true))), None, Some(id));
    assert_eq!(restored.tabs.len(), 1);
    assert_eq!(restored.file_viewers[&id].document.as_ref(), &Document::from_text("new".into(), true));
}

const CTRL: Mods = Mods { ctrl: true, shift: false, alt: false, meta: false };

#[test]
fn markdown_wraps_command_output_and_status_in_a_safe_fence() {
    assert_eq!(command_markdown("make test", Some(3), "ok 1\nok 2\n"), "```console\n$ make test\nok 1\nok 2\n```\n\nExit code: 3\n");
    let tricky = command_markdown("", None, "use ```rust\n````\n");
    assert!(tricky.starts_with("`````console\nuse ```rust\n````\n`````\n"));
    assert!(!tricky.contains("Exit code"));
}

#[test]
fn markdown_export_applies_configured_patterns_to_command_and_output() {
    let (mut a, pane) = app();
    let mut config = a.config().clone();
    config.privacy.mask_secrets = crate::config::MaskSecrets::CopiesAndExports;
    config.privacy.secret_patterns = vec!["make test|ok [12]".into()];
    a.set_config(config);
    let command = ids(&a, pane).into_iter().min().unwrap();
    a.export_command_markdown(pane, &command.to_string());
    assert!(a.take_effects().iter().any(|effect| matches!(effect, Effect::OpenText { text, .. }
        if text.contains("$ [redacted]\n[redacted]\n[redacted]") && !text.contains("make test"))));
}

#[test]
fn welcome_lists_live_bindings_and_config_path_beside_the_shell() {
    let (mut a, shell) = app();
    let mut config = a.config().clone();
    config.hotkeys.insert("command-selector".into(), vec!["Ctrl-K Ctrl-P".into()]);
    a.set_config(config);
    a.set_config_path(Some("test/config.toml".into()));
    a.open_welcome();
    assert_eq!(a.focused_pane(), Some(shell));
    let viewer = a.panes.values().find(|p| p.profile.viewer).unwrap();
    let text = viewer.terminal.lock().buffer_text();
    assert!(text.contains("Ctrl-K Ctrl-P"));
    assert!(text.contains("test/config.toml"));
    for action in [Action::NewTab, Action::ProfileSelector, Action::SplitRight, Action::Settings, Action::Search] {
        assert!(text.contains(&a.shortcut_text(action)));
    }
}

#[test]
fn bookmarks_cycle_in_both_directions() {
    let marks = [2, 5, 9].into();
    assert_eq!(next_bookmark(&marks, None, false), Some(2));
    assert_eq!(next_bookmark(&marks, None, true), Some(9));
    assert_eq!(next_bookmark(&marks, Some(5), false), Some(9));
    assert_eq!(next_bookmark(&marks, Some(9), false), Some(2));
    assert_eq!(next_bookmark(&marks, Some(2), true), Some(9));
    assert_eq!(next_bookmark(&Default::default(), None, true), None);
}

#[test]
fn the_history_overlay_toggles_bookmarks_and_marks_them() {
    let (mut a, pane) = app();
    a.run(Action::CommandHistory);
    assert!(matches!(a.overlay.as_ref().map(|o| o.kind), Some(OverlayKind::CommandHistory(_))));
    a.on_event(Event::Key { key: Key::Char('B'), mods: CTRL, pressed: true });
    let o = a.overlay.as_ref().unwrap();
    assert_eq!(o.items.iter().filter(|p| p.label.starts_with("★ ")).count(), 1);
    assert_eq!(a.command_bookmarks[&pane].ids.len(), 1);
    a.on_event(Event::Key { key: Key::Char('B'), mods: CTRL, pressed: true });
    assert!(a.command_bookmarks[&pane].ids.is_empty());
}

#[test]
fn jumping_between_bookmarks_follows_their_order() {
    let (mut a, pane) = app();
    let all = ids(&a, pane);
    for id in &all {
        a.toggle_command_bookmark(pane, &id.to_string());
    }
    a.run(Action::NextBookmark);
    assert_eq!(a.command_bookmarks[&pane].current, Some(all.iter().copied().min().unwrap()));
    a.run(Action::NextBookmark);
    assert_eq!(a.command_bookmarks[&pane].current, Some(all.iter().copied().max().unwrap()));
    a.run(Action::PreviousBookmark);
    assert_eq!(a.command_bookmarks[&pane].current, Some(all.iter().copied().min().unwrap()));
}

#[test]
fn exporting_a_command_opens_markdown_text() {
    let (mut a, pane) = app();
    let id = ids(&a, pane).into_iter().min().unwrap();
    a.export_command_markdown(pane, &id.to_string());
    let text = a.take_effects().into_iter().find_map(|e| if let Effect::OpenText { name, text } = e { Some((name, text)) } else { None }).unwrap();
    assert_eq!(text.0, format!("command-{id}.md"));
    assert!(text.1.contains("$ make test\nok 1\nok 2\n```"));
    assert!(text.1.contains("Exit code: 3"));
}

#[test]
fn a_failed_export_names_the_file_and_the_reason() {
    let (mut a, _) = app();
    a.export_failed("command-1.md", "disk full");
    assert_eq!(a.tab_toast.as_ref().unwrap().text, "Cannot write command-1.md: disk full");
}

#[test]
fn a_viewer_tab_shows_output_ignores_typing_and_is_not_saved() {
    let (mut a, pane) = app();
    let id = ids(&a, pane).into_iter().min().unwrap();
    let tabs = a.tabs.len();
    a.open_command_in_tab(pane, &id.to_string());
    assert_eq!(a.tabs.len(), tabs + 1);
    let viewer = a.focused_pane().unwrap();
    assert!(a.terminal(viewer).unwrap().lock().buffer_text().contains("ok 2"));
    a.write(viewer, b"x".to_vec());
    assert!(a.panes.contains_key(&viewer));
    assert!(a.take_effects().iter().all(|e| !matches!(e, Effect::Spawn { .. })));
    assert_eq!(a.snapshot().tabs.len(), tabs);
}

#[test]
fn the_whole_buffer_opens_in_a_tab() {
    let (mut a, _) = app();
    a.run(Action::OpenBufferTab);
    let viewer = a.focused_pane().unwrap();
    let text = a.terminal(viewer).unwrap().lock().buffer_text();
    assert!(text.contains("make test") && text.contains("a b"));
}

#[test]
fn a_private_tab_is_marked_and_left_out_of_the_session() {
    let (mut a, _) = app();
    let saved = a.snapshot().tabs.len();
    a.run(Action::NewPrivateTab);
    let pane = a.focused_pane().unwrap();
    assert!(a.panes[&pane].profile.private);
    assert!(a.tab_title(a.active).starts_with("Private: "));
    assert_eq!(a.snapshot().tabs.len(), saved);
    let launch = a.panes[&pane].pending.as_ref().unwrap();
    assert!(launch.private);
    a.run(Action::SplitRight);
    let split = a.focused_pane().unwrap();
    assert_ne!(split, pane);
    assert!(a.panes[&split].profile.private);
    let closed = a.closed_tabs.len();
    a.run(Action::CloseTab);
    assert_eq!(a.closed_tabs.len(), closed);
}

#[test]
fn command_bookmarks_keep_filter_and_refresh_on_new_output_or_expiry() {
    let (mut a, pane) = app();
    a.run(Action::CommandHistory);
    a.overlay.as_mut().unwrap().set_query("make");
    let id = a.overlay.as_ref().unwrap().selected_value().unwrap();
    let old = a.overlay.as_ref().unwrap().items[0].label.as_ptr();
    a.toggle_command_bookmark(pane, &id);
    assert_eq!(a.overlay.as_ref().unwrap().items[0].label.as_ptr(), old);
    assert_eq!(a.overlay.as_ref().unwrap().selected_value(), Some(id.clone()));
    assert_eq!(a.overlay.as_ref().unwrap().shown.len(), 1);
    a.terminal(pane).unwrap().lock().feed(b"\x1b]133;B\x07make second\r\n\x1b]133;C\x07out\r\n\x1b]133;D;0\x07");
    a.toggle_command_bookmark(pane, &id);
    assert_eq!(a.overlay.as_ref().unwrap().shown.len(), 2);
    assert_eq!(a.overlay.as_ref().unwrap().selected_value(), Some(id.clone()));
    a.toggle_command_bookmark(pane, &id);
    a.terminal(pane).unwrap().lock().feed(b"\x1b[?1049h");
    a.jump_bookmark(true);
    assert!(a.command_bookmarks[&pane].ids.is_empty());
}

#[test]
fn viewer_line_endings_preserve_isolated_carriage_returns_and_unicode() {
    for s in ["", "\r\n", "\na\n", "a\r\r\nb\nc", "界\rx\n\nz\r\n", "e\u{301}\r\nδ\n"] {
        assert_eq!(viewer_text(s), s.trim_end_matches(['\r', '\n']).replace("\r\n", "\n").replace('\n', "\r\n"));
    }
    assert!(matches!(viewer_text("a\r\nb\n"), std::borrow::Cow::Borrowed("a\r\nb")));
}
