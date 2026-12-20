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
