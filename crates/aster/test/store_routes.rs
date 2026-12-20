use super::*;
use aster_core::{app::{App, Effect}, config::Config, input::Event, notifications::NotificationEnd, profile::Profile};

#[test]
fn program_notification_follows_moved_pane_after_source_closes() {
    for dismiss in [true, false] {
        let app = || App::new(Config::default(), vec![Profile::new("local", "Shell", "shell", &[])], true, None, Arc::new(|| {}));
        let mut source = app();
        let mut dest = app();
        source.open_default_tab();
        let pane = source.cli_focused_id().unwrap();
        source.open_default_tab();
        source.take_effects();
        source.terminal(pane).unwrap().lock().feed(b"\x1b]99;i=build:c=1:a=report;Build\x07");
        source.woken();
        let note = source.take_effects().into_iter().find_map(|e| if let Effect::Notify(n) = e { Some(n) } else { None }).unwrap();
        let mut routes = Notifications::default();
        routes.register(&note);
        assert!(source.move_live_pane(pane, &mut dest));
        drop(source);
        let target = note.target;
        drop(note);
        dest.take_effects();
        let mut delivered = 0;
        for _ in 0..2 {
            if let Some(id) = routes.resolve(1, target, true, |p| dest.terminal(p).map(|_| 2), |_| unreachable!()) {
                assert_eq!(id, 2);
                delivered += 1;
                dest.on_event(if dismiss { Event::NotificationEnded(target, NotificationEnd::Dismissed) } else { Event::NotificationClicked(target) });
            }
        }
        assert_eq!(delivered, 1);
        assert_eq!(dest.take_effects().into_iter().filter(|e| matches!(e, Effect::Write { pane: p, .. } if *p == pane)).count(), 1);
    }
}

#[test]
fn tab_notification_follows_live_tab_but_surface_retry_stays_local() {
    let app = || App::new(Config::default(), vec![Profile::new("local", "Shell", "shell", &[])], true, None, Arc::new(|| {}));
    let mut source = app();
    let mut dest = app();
    let empty = source.window_notification_target();
    assert_eq!(empty, Target::Window(None));
    source.open_default_tab();
    let pane = source.cli_focused_id().unwrap();
    let key = source.cli_panes()[0].tab;
    let retry = source.window_notification_target();
    assert_eq!(retry, Target::Window(Some(key)));
    assert!(source.move_live_pane(pane, &mut dest));
    drop(source);
    let mut routes = Notifications::default();
    for consume in [false, true] {
        let mut resolve = |target| routes.resolve(1, target, consume, |_| unreachable!(), |k| dest.cli_target(k, true).then_some(2));
        assert_eq!(resolve(Target::Tab(key)), Some(2));
        assert_eq!(resolve(retry), Some(1));
        assert_eq!(resolve(empty), Some(1));
    }
    assert_eq!(routes.resolve(1, Target::Tab(0), true, |_| unreachable!(), |_| Some(2)), Some(2));
    assert_eq!(routes.resolve(1, Target::Tab(key), true, |_| unreachable!(), |_| None), Some(1));
}
