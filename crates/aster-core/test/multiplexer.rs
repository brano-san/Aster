use super::*;
use crate::{config::Config, profile::Profile};
use std::sync::Arc;

fn entered() -> (App, PaneId, u64) {
    let mut app = App::new(Config::default(), vec![Profile::new("local:test", "Test", "shell", &[])], true, None, Arc::new(|| {}));
    app.open_default_tab();
    let source = app.focused_pane().unwrap();
    app.mux_event(source, Event::Enter);
    let token = app.multiplexers.groups[&source].token;
    (app, source, token)
}

#[test]
fn window_listing_accepts_the_32nd_window_and_rejects_the_33rd() {
    let (mut app, source, token) = entered();
    for id in 1..=32 { app.mux_event(source, Event::Listed(token, id, Layout::Pane(id), id.to_string())); }
    assert_eq!(app.multiplexers.groups[&source].found.len(), 32);
    assert!(!app.multiplexers.groups[&source].truncated);
    app.mux_event(source, Event::Listed(token, 33, Layout::Pane(33), "33".into()));
    assert_eq!(app.multiplexers.groups[&source].found.len(), 32);
    assert!(app.multiplexers.groups[&source].truncated);
    app.mux_event(source, Event::ListEnd(Some(token), true));
    let windows = &app.multiplexers.groups[&source].windows;
    assert!(windows.contains_key(&32));
    assert!(!windows.contains_key(&33));
}

#[test]
fn immediate_reattach_requires_a_successful_listing_in_the_previous_session() {
    for success in [false, true] {
        let (mut app, source, token) = entered();
        app.mux_event(source, Event::Listed(token, 1, Layout::Pane(1), "one".into()));
        app.mux_event(source, Event::ListEnd(Some(token), success));
        app.mux_event(source, Event::Exit);
        app.take_effects();
        app.mux_event(source, Event::Enter);
        assert_eq!(app.take_effects().iter().any(|e| matches!(e, Effect::Write {bytes,..} if bytes.starts_with(b"list-windows"))), success);
    }
}

#[test]
fn overloaded_output_warns_without_blocking_or_retaining_the_terminal() {
    let (mut app, source, token) = entered();
    app.mux_event(source, Event::Listed(token, 1, Layout::Pane(7), "one".into()));
    app.mux_event(source, Event::ListEnd(Some(token), true));
    let leaf = app.multiplexers.groups[&source].leaves[&7];
    let terminal = app.terminal(leaf).unwrap().clone();
    let _guard = terminal.lock();
    let owners = Arc::strong_count(&terminal);
    app.mux_event(source, Event::Output(7, vec![b'x'; 4 * 1024 * 1024 + 1]));
    assert!(app.tab_toast.as_ref().is_some_and(|toast| toast.text.contains("skipped")));
    assert_eq!(Arc::strong_count(&terminal), owners);
}

#[test]
fn queued_output_has_byte_and_message_limits_and_weak_ownership() {
    let (app, source, _) = entered();
    let terminal = app.terminal(source).unwrap();
    let owners = Arc::strong_count(terminal);
    let (sender, rx) = sync_channel(2);
    let mut output = Output { sender, bytes: Default::default(), warned: false };
    assert!(!output.send(terminal, vec![1; OUTPUT_BYTES]));
    assert!(output.send(terminal, vec![2]));
    assert!(!output.send(terminal, vec![3]));
    assert_eq!(Arc::strong_count(terminal), owners);
    assert_eq!(rx.try_recv().unwrap().data.len(), OUTPUT_BYTES);
    output.bytes.store(0, Ordering::Relaxed);
    assert!(!output.send(terminal, vec![4]));
    assert!(!output.send(terminal, vec![5]));
    assert!(output.send(terminal, vec![6]));
    assert_eq!(output.bytes.load(Ordering::Relaxed), 2);
    assert_eq!(rx.try_recv().unwrap().data.as_ref(), [4]);
    assert_eq!(rx.try_recv().unwrap().data.as_ref(), [5]);
}

#[test]
fn remote_panes_cannot_be_shared_with_a_second_window_or_local_tab() {
    let (mut app, source, token) = entered();
    app.mux_event(source, Event::Listed(token, 1, Layout::Pane(7), "one".into()));
    app.mux_event(source, Event::ListEnd(Some(token), true));
    let leaf = app.multiplexers.groups[&source].leaves[&7];
    app.mux_event(source, Event::Tree(2, Layout::Pane(7)));
    assert_eq!(app.tabs.len(), 2);
    app.mux_event(source, Event::Closed(2));
    assert!(app.panes.contains_key(&leaf));
    app.run(crate::keymap::Action::CombineTabs);
    assert_eq!(app.tabs.len(), 2);
    app.open_view("preview".into(), "data", Some(leaf));
    assert_eq!(app.tabs.len(), 3);
    app.mux_event(source, Event::Closed(1));
    assert_eq!(app.tabs.len(), 2);
    assert!(app.panes.contains_key(&source));
}

#[test]
fn restarting_a_source_releases_routes_and_reordered_tabs() {
    let (mut app, source, token) = entered();
    app.mux_event(source, Event::Listed(token, 1, Layout::Pane(7), "one".into()));
    app.mux_event(source, Event::ListEnd(Some(token), true));
    app.tabs.swap(0, 1);
    let p = app.panes.get_mut(&source).unwrap();
    p.retry_launch = p.pending.take().map(Box::new);
    app.restart_session(source);
    assert!(app.multiplexers.routes.is_empty());
    assert_eq!(app.tabs.len(), 1);
    assert_eq!(app.focused_pane(), Some(source));
}

#[test]
fn queued_mux_chunks_keep_order_and_wake_once_per_bounded_batch() {
    let (app, source, _) = entered();
    let terminal = app.terminal(source).unwrap().clone();
    let wakes = std::cell::Cell::new(0);
    for batch in 0..40 {
        let (sender, rx) = sync_channel(OUTPUT_MESSAGES);
        let mut output = Output { sender, bytes: Default::default(), warned: false };
        let bytes = output.bytes.clone();
        for index in 0..250 {
            let text = format!("\r{:04}{}", 250 * batch + index, " ".repeat(59));
            assert!(!output.send(&terminal, text.into_bytes()));
        }
        assert_eq!(bytes.load(Ordering::Relaxed), 16_000);
        drop(output);
        drain_output(rx, &bytes, || wakes.set(wakes.get() + 1));
        assert_eq!(bytes.load(Ordering::Relaxed), 0);
    }
    assert_eq!(wakes.get(), 320);
    let mut last = String::new();
    terminal.lock().read_logical_text(0, &mut last);
    assert!(last.starts_with("9999"));
    let (sender, rx) = sync_channel(2);
    let mut output = Output { sender, bytes: Default::default(), warned: false };
    let bytes = output.bytes.clone();
    assert!(!output.send(&terminal, vec![b'x'; 65_536]));
    assert!(!output.send(&terminal, vec![b'y']));
    drop(output);
    wakes.set(0);
    drain_output(rx, &bytes, || wakes.set(wakes.get() + 1));
    assert_eq!(wakes.get(), 2);
    assert_eq!(bytes.load(Ordering::Relaxed), 0);
}

#[test]
fn pending_listing_blocks_moving_the_source_until_exit() {
    let (mut app, source, _) = entered();
    let mut dest = App::new(Config::default(), Vec::new(), true, None, Arc::new(|| {}));
    assert!(app.mux_source(source).is_none());
    assert!(!app.move_live_pane(source, &mut dest));
    app.request_pane_windows();
    assert!(!app.take_effects().iter().any(|e| matches!(e, Effect::ListPaneWindows(_))));
    app.mux_event(source, Event::Exit);
    assert!(app.move_live_pane(source, &mut dest));
}

#[test]
fn truncated_names_budget() {
    let (mut app, source, token) = entered();
    for batch in 0..40 {
        app.mux_event(source, Event::ListStart(token));
        for n in 1..=33 {
            let id = batch * 33 + n;
            app.mux_event(source, Event::Listed(token, id, Layout::Pane(id), id.to_string()));
        }
        app.mux_event(source, Event::ListEnd(Some(token), true));
    }
    let group = &app.multiplexers.groups[&source];
    assert_eq!(group.names.len(), 32);
    assert_eq!(group.names[&1], "1");
    assert_eq!(group.windows.len(), 32);
}

#[test]
fn complete_listing_can_swap_panes_between_two_live_windows() {
    for reverse in [true, false] {
        let (mut app, source, token) = entered();
        let list = |app: &mut App, mut pairs: [(u32, u32); 2]| {
            app.mux_event(source, Event::ListStart(token));
            if reverse { pairs.reverse(); }
            for (window, remote) in pairs {
                app.mux_event(source, Event::Listed(token, window, Layout::Pane(remote), window.to_string()));
            }
            app.mux_event(source, Event::ListEnd(Some(token), true));
        };
        list(&mut app, [(1, 7), (2, 8)]);
        let leaves = app.multiplexers.groups[&source].leaves.clone();
        let original = app.terminal(leaves[&7]).unwrap().clone();
        list(&mut app, [(1, 8), (2, 7)]);
        for (window, remote) in [(1, 8), (2, 7)] {
            let group = &app.multiplexers.groups[&source];
            let tab = app.tabs.iter().find(|t| t.key == group.windows[&window]).unwrap();
            assert_eq!(tab.focus, leaves[&remote]);
            assert_eq!(tab.root.panes(), [leaves[&remote]]);
            assert_eq!(app.multiplexers.routes[&tab.focus], (source, remote));
        }
        list(&mut app, [(1, 7), (2, 7)]);
        assert_eq!(app.multiplexers.groups[&source].leaves, leaves);
        list(&mut app, [(3, 7), (2, 9)]);
        assert!(Arc::ptr_eq(&original, app.terminal(leaves[&7]).unwrap()));
        assert!(!app.panes.contains_key(&leaves[&8]));
    }
}

#[test]
fn oversized_complete_listing_keeps_usable_windows() {
    let split = |a, b| Layout::Split { horizontal: true, first: 20, total: 40, a: Box::new(a), b: Box::new(b) };
    for count in [64, 65, 66, 99] {
        let (mut app, source, token) = entered();
        for first in (0..count).step_by(3) {
            let tree = match count - first {
                1 => Layout::Pane(first),
                2 => split(Layout::Pane(first), Layout::Pane(first+1)),
                _ => split(Layout::Pane(first), split(Layout::Pane(first+1), Layout::Pane(first+2))),
            };
            app.mux_event(source, Event::Listed(token, first, tree, first.to_string()));
        }
        app.mux_event(source, Event::ListEnd(Some(token), true));
        let group = &app.multiplexers.groups[&source];
        assert_eq!(group.leaves.len(), if count == 64 { 64 } else { 63 });
        assert!(group.verified);
        assert_eq!(group.warned, count > 64);
    }
}

#[test]
fn layout_and_repeated_list_keep_local_title() {
    let (mut app, source, token) = entered();
    let list = |app: &mut App, name: &str| {
        app.mux_event(source, Event::ListStart(token));
        app.mux_event(source, Event::Listed(token, 1, Layout::Pane(7), name.into()));
        app.mux_event(source, Event::ListEnd(Some(token), true));
    };
    list(&mut app, "one");
    let key = app.multiplexers.groups[&source].windows[&1];
    let i = app.tabs.iter().position(|t| t.key == key).unwrap();
    app.tabs[i].title = Some("local".into());
    app.mux_event(source, Event::Tree(1, Layout::Pane(7)));
    assert_eq!(app.tabs[i].title.as_deref(), Some("local"));
    list(&mut app, "one");
    assert_eq!(app.tabs[i].title.as_deref(), Some("local"));
    list(&mut app, "two");
    assert_eq!(app.tabs[i].title.as_deref(), Some("two"));
}
