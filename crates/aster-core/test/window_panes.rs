use super::*;
use crate::{config::Config, keymap::Action, profile::Profile};
use std::sync::{Arc, atomic::AtomicU64};

#[test]
fn live_move_keeps_the_terminal_and_routes_queued_and_future_events_to_its_window() {
    let panes = Arc::new(AtomicU64::new(1));
    let transfers = Arc::new(AtomicU64::new(1));
    let window = || {
        let mut a = App::new(Config::default(), vec![Profile::new("shell", "Shell", "sh", &[])], true, None, Arc::new(|| {}));
        a.share_window_ids(panes.clone(), transfers.clone());
        a.open_default_tab();
        a
    };
    let mut source = window();
    let mut dest = window();
    let first = source.focused_pane().unwrap();
    source.run(Action::SplitRight);
    let moved = source.focused_pane().unwrap();
    let vt = source.focused_terminal().unwrap();
    source.take_effects();
    dest.take_effects();
    vt.lock().feed(b"before\x1b]0;queued\x07\x1b[5n");
    source.terminal(first).unwrap().lock().feed(b"\x1b]0;original\x07");
    assert!(source.move_live_pane(moved, &mut dest));
    assert_eq!(source.focused_pane(), Some(first));
    assert_eq!(dest.focused_pane(), Some(moved));
    assert!(Arc::ptr_eq(&vt, dest.terminal(moved).unwrap()));
    assert!(source.terminal(moved).is_none());
    dest.woken();
    assert_eq!(dest.panes[&moved].title.as_deref(), Some("queued"));
    source.woken();
    assert_eq!(source.panes[&first].title.as_deref(), Some("original"));
    assert!(dest.take_effects().iter().any(|e| matches!(e, Effect::Write { pane, bytes, .. } if *pane == moved && bytes == b"\x1b[0n")));
    assert!(!source.take_effects().iter().any(|e| matches!(e, Effect::Kill { .. } | Effect::Write { .. })));
    vt.lock().feed(b" after\x1b]0;new owner\x07");
    dest.woken();
    assert_eq!(dest.panes[&moved].title.as_deref(), Some("new owner"));
    assert!(vt.lock().screen_text().contains("before after"));
    assert!(dest.move_live_pane(moved, &mut source));
    assert!(Arc::ptr_eq(&vt, source.terminal(moved).unwrap()));
    assert!(!dest.move_live_pane(moved, &mut source));
}

#[test]
fn moving_a_live_pane_drops_previous_window_render_rows() {
    let mut a = App::new(Config::default(), vec![Profile::new("shell", "Shell", "shell", &[])], true, None, Arc::new(|| {}));
    let mut b = App::new(Config::default(), vec![], true, None, Arc::new(|| {}));
    a.open_default_tab();
    let pane = a.focused_pane().unwrap();
    a.panes.get_mut(&pane).unwrap().row_cache.rows.push(Default::default());
    assert!(a.move_live_pane(pane, &mut b));
    assert!(b.panes[&pane].row_cache.rows.is_empty());
}

fn pair() -> (App, App) {
    let panes = Arc::new(AtomicU64::new(1));
    let transfers = Arc::new(AtomicU64::new(1));
    let window = || {
        let mut a = App::new(Config::default(), vec![Profile::new("local:shell", "Shell", "sh", &[])], true, None, Arc::new(|| {}));
        a.share_window_ids(panes.clone(), transfers.clone());
        a.set_viewport(1000, 700, 1.0);
        a.open_default_tab();
        a.take_effects();
        a
    };
    (window(), window())
}

#[test]
fn moving_an_inspected_pane_stops_its_recording() {
    let (mut a, mut b) = pair();
    let pane = a.focused_pane().unwrap();
    a.run(Action::TerminalInspector);
    a.run(Action::InspectorRecord);
    let vt = a.terminal(pane).unwrap().clone();
    assert!(vt.lock().inspecting_recording());
    assert!(a.move_live_pane(pane, &mut b));
    assert!(!vt.lock().inspecting_recording());
    assert!(vt.lock().inspection_recording().is_err());
    assert!(a.inspectors.is_empty() && b.inspectors.is_empty());
}

#[test]
fn a_startup_file_preview_still_applies_after_either_pane_moves() {
    use crate::input::{Key, Mods};
    use aster_proto::remote_shell::{Command, Report};
    for move_viewer in [true, false] {
        for confirm in [true, false] {
            let (mut a, mut b) = pair();
            let mut profile = Profile::new("ssh:box", "Box", "ssh", &[]);
            profile.ssh = Some("me@box".into());
            a.open_tab(profile);
            let pane = a.focused_pane().unwrap();
            a.remote_shell_report(pane, Report::Preview { token: 17, file: "~/.bashrc".into(), removed: String::new(), added: "x\n".into() });
            let viewer = a.focused_pane().unwrap();
            assert!(a.move_live_pane(if move_viewer { viewer } else { pane }, &mut b));
            let owner = if move_viewer { &mut b } else { &mut a };
            assert_eq!(owner.focused_pane(), Some(viewer));
            owner.take_effects();
            let mods = if confirm { Mods { ctrl: true, ..Mods::NONE } } else { Mods::NONE };
            assert!(owner.hook_preview_key(if confirm { Key::Enter } else { Key::Escape }, mods));
            assert!(!owner.panes.contains_key(&viewer) && owner.hook_previews.is_empty());
            assert_eq!(owner.take_effects().iter().any(|e| matches!(e, Effect::RemoteShell { pane: p, command: Command::Apply(17) } if *p == pane)), confirm);
        }
    }
}

#[test]
fn applying_a_preview_reaches_the_connection_before_its_window_closes() {
    use crate::input::{Key, Mods};
    use aster_proto::remote_shell::{Command, Report};
    let (mut a, mut b) = pair();
    b.tabs.clear();
    b.config.terminal.close_window_with_last_tab = true;
    let pane = a.focused_pane().unwrap();
    a.panes.get_mut(&pane).unwrap().profile.ssh = Some("me@box".into());
    a.remote_shell_report(pane, Report::Preview { token: 17, file: "~/.bashrc".into(), removed: String::new(), added: "x\n".into() });
    let viewer = a.focused_pane().unwrap();
    assert!(a.move_live_pane(viewer, &mut b));
    b.take_effects();
    assert!(b.hook_preview_key(Key::Enter, Mods { ctrl: true, ..Mods::NONE }));
    let effects = b.take_effects();
    let apply = effects.iter().position(|e| matches!(e, Effect::RemoteShell { command: Command::Apply(17), .. })).unwrap();
    let close = effects.iter().position(|e| matches!(e, Effect::Close)).unwrap();
    assert!(apply < close);
}

#[test]
fn clipboard_decisions_move_with_the_pane_and_stay_bound_to_the_session() {
    use crate::{config::{ClipboardRead, ClipboardWrite}, input::PasteTarget, paste::PasteButton};
    let (mut a, mut b) = pair();
    for app in [&mut a, &mut b] {
        app.config.terminal.clipboard_write = ClipboardWrite::Ask;
        app.config.terminal.clipboard_read = ClipboardRead::Ask;
    }
    let pane = a.focused_pane().unwrap();
    let generation = a.panes[&pane].generation;
    a.allow_clipboard_write(pane, "x".into(), true);
    a.decide_program_read(PasteTarget::ProgramClipboard { pane, generation, selection: b'c', bell: false }, PasteButton::Deny);
    assert!(a.move_live_pane(pane, &mut b));
    b.take_effects();
    b.program_clipboard_write(pane, "z".into());
    assert!(b.paste_confirm.is_none());
    assert!(b.take_effects().iter().any(|e| matches!(e, Effect::SetClipboard(text) if text == "z")));
    b.program_clipboard_read(pane, generation, b'c', false);
    assert!(b.paste_confirm.is_none());
    b.panes.get_mut(&pane).unwrap().generation += 1;
    b.program_clipboard_read(pane, generation + 1, b'c', false);
    assert!(b.paste_confirm.is_some());
}

#[test]
fn open_and_waiting_clipboard_questions_move_with_the_pane() {
    use crate::{config::{ClipboardRead, ClipboardWrite}, paste::PasteReason};
    let (mut a, mut b) = pair();
    let other = a.focused_pane().unwrap();
    a.open_default_tab();
    let pane = a.focused_pane().unwrap();
    for app in [&mut a, &mut b] {
        app.config.terminal.clipboard_write = ClipboardWrite::Ask;
        app.config.terminal.clipboard_read = ClipboardRead::Ask;
    }
    let generation = a.panes[&pane].generation;
    a.program_clipboard_write(pane, "asked".into());
    a.program_clipboard_read(pane, generation, b'c', false);
    a.program_clipboard_write(other, "stays".into());
    assert!(a.move_live_pane(pane, &mut b));
    assert_eq!(a.paste_confirm.as_ref().unwrap().text, "stays");
    let first = b.paste_confirm.as_ref().unwrap();
    assert_eq!((&first.reason, first.source.as_ref().unwrap().0), (&PasteReason::ClipboardRead, pane));
    b.paste_confirm = None;
    b.show_next_clipboard_write();
    assert_eq!(b.paste_confirm.as_ref().unwrap().text, "asked");
}

#[test]
fn moving_either_inspector_pane_ends_the_inspection_with_a_visible_line() {
    for move_viewer in [true, false] {
        let (mut a, mut b) = pair();
        let pane = a.focused_pane().unwrap();
        a.run(Action::TerminalInspector);
        let viewer = a.focused_pane().unwrap();
        a.run(Action::InspectorRecord);
        let vt = a.terminal(pane).unwrap().clone();
        assert!(a.move_live_pane(if move_viewer { viewer } else { pane }, &mut b));
        assert!(!vt.lock().inspecting_recording());
        assert!(a.inspectors.is_empty() && b.inspectors.is_empty());
        let (viewer_owner, source_owner) = if move_viewer { (&b, &mut a) } else { (&a, &mut b) };
        let text = viewer_owner.terminal(viewer).unwrap().lock().screen_text();
        assert!(text.contains("Inspection ended. The text above is the last captured state."), "{text}");
        source_owner.activate(source_owner.tabs.iter().position(|tab| tab.root.contains(pane)).unwrap());
        source_owner.run(Action::TerminalInspector);
        let reopened = source_owner.focused_pane().unwrap();
        assert!(reopened != viewer && source_owner.inspectors.contains_key(&reopened));
        assert!(vt.lock().inspection_recording().is_err());
    }
}
