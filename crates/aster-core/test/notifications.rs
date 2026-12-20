use super::*;
use crate::config::Config;
use crate::input::Event;
use crate::keymap::Action;
use crate::profile::Profile;
use std::sync::Arc;

#[test]
fn activity_waits_for_prior_quiet_and_announces_once_between_visits() {
    let start = Instant::now();
    let t = |seconds| start + Duration::from_secs(seconds);
    let silence = Duration::from_secs(10);
    let mut activity = Activity::new(start);
    assert!(!activity.observe(t(3), true, true, silence));
    assert!(!activity.observe(t(12), true, true, silence));
    assert!(!activity.observe(t(21), true, false, silence));
    assert!(activity.observe(t(22), true, true, silence));
    assert!(!activity.observe(t(32), true, true, silence));
    assert!(!activity.observe(t(33), false, false, silence));
    assert!(activity.observe(t(42), true, true, silence));
}

#[test]
fn background_notification_click_selects_the_tab_after_it_moves() {
    let mut config = Config::default();
    config.notifications.activity = true;
    let mut app = App::new(config, vec![Profile::new("local", "Shell", "shell", &[])], true, None, Arc::new(|| {}));
    app.open_default_tab();
    app.open_default_tab();
    let pane = app.tabs[0].focus;
    let tab = app.tabs[0].key;
    let now = Instant::now();
    app.poll_background_activity(now);
    app.terminal(pane).unwrap().lock().feed(b"finished");
    app.poll_background_activity(now + Duration::from_secs(12));
    assert!(app.take_effects().into_iter().any(|effect| matches!(effect, Effect::Notify(notification) if notification.target == Target::Tab(tab))));
    app.tabs.swap(0, 1);
    app.active = 0;
    app.on_event(Event::NotificationClicked(Target::Tab(tab)));
    assert_eq!(app.focused_pane(), Some(pane));
}

fn output_watch_app() -> App {
    let mut config = Config::default();
    config.appearance.animations = crate::config::Animations::Off;
    let mut app = App::new(config, vec![Profile::new("local", "Shell", "shell", &[])], true, None, Arc::new(|| {}));
    app.open_default_tab();
    app.take_effects();
    app
}

#[test]
fn program_notification_click_focuses_the_requesting_split() {
    let mut app = output_watch_app();
    app.on_event(Event::Focus(true));
    let pane = app.focused_pane().unwrap();
    app.run(Action::SplitRight);
    app.take_effects();
    app.terminal(pane).unwrap().lock().feed(b"\x1b]777;notify;Ready;Input needed\x07");
    app.woken();
    let note = app.take_effects().into_iter().find_map(|e| if let Effect::Notify(n) = e { Some(n) } else { None }).unwrap();
    assert_eq!(note.title, "Ready");
    assert_eq!(note.body, "Input needed");
    app.on_event(Event::NotificationClicked(note.target));
    assert_eq!(app.focused_pane(), Some(pane));
}

#[test]
fn program_notifications_obey_focus_policy_and_pane_rate_limit() {
    let mut notes = ProgramNotes::default();
    let now = Instant::now();
    assert!(notes.admit(now));
    assert!(!notes.admit(now + Duration::from_millis(1999)));
    assert!(notes.admit(now + Duration::from_secs(2)));
    use crate::config::ProgramNotifications::*;
    for (policy, focused, count) in [(Off, false, 0), (WhenNotFocused, true, 0), (WhenNotFocused, false, 1), (Always, true, 1)] {
        let mut app = output_watch_app();
        let pane = app.focused_pane().unwrap();
        app.config.notifications.from_programs = policy;
        app.on_event(Event::Focus(focused));
        for _ in 0..2 { app.program_notify(pane, String::new(), "body".into(), "id".into(), Default::default(), true); }
        assert_eq!(app.take_effects().iter().filter(|e| matches!(e, Effect::Notify(_))).count(), count);
    }
}

#[test]
fn program_notification_click_reports_once_and_close_invalidates_clicks() {
    for close in [true, false] {
        let mut app = output_watch_app();
        let pane = app.focused_pane().unwrap();
        app.on_event(Event::Focus(false));
        app.program_notify(pane, "title".into(), "body".into(), "test".into(), aster_vt::NotificationReports { activation: true, close: false }, true);
        let note = app.take_effects().into_iter().find_map(|e| if let Effect::Notify(note) = e { Some(note) } else { None }).unwrap();
        if close { app.close_program_note(pane, "test"); }
        assert_eq!(note.is_withdrawn(), close);
        for _ in 0..2 { app.notification_clicked(note.target); }
        assert_eq!(app.take_effects().iter().filter(|e| matches!(e, Effect::Write { pane: p, bytes, .. } if *p == pane && bytes == b"\x1b]99;i=test;\x1b\\")).count(), usize::from(!close));
    }
}

#[test]
fn next_output_watch_notifies_once_for_any_pane_in_a_background_tab() {
    let mut app = output_watch_app();
    let first = app.focused_pane().unwrap();
    for _ in 0..3 { app.terminal(first).unwrap().lock().feed(b"earlier"); }
    app.run(Action::SplitRight);
    let second = app.focused_pane().unwrap();
    let tab = app.tabs[0].key;
    app.take_effects();
    app.run(Action::NotifyOutput);
    assert_eq!(app.tabs[0].output_watch, Some(3));
    assert!(app.take_effects().iter().any(|effect| matches!(effect, Effect::Timer(_))));
    app.on_timer();
    assert_eq!(app.tabs[0].output_watch, Some(3));
    assert!(app.take_effects().iter().any(|effect| matches!(effect, Effect::Timer(_))));
    app.open_default_tab();
    app.terminal(second).unwrap().lock().feed(b"new output");
    app.on_timer();
    assert!(app.tabs[0].output_watch.is_none());
    app.terminal(second).unwrap().lock().feed(b"more output");
    app.woken();
    let notes: Vec<_> = app.take_effects().into_iter().filter_map(|effect| {
        if let Effect::Notify(note) = effect { Some(note) } else { None }
    }).collect();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].target, Target::Tab(tab));
    assert_eq!(notes[0].title, "New output");
}

#[test]
fn next_output_watch_uses_window_focus_for_the_active_tab() {
    let mut app = output_watch_app();
    let pane = app.focused_pane().unwrap();
    let key = app.tabs[0].key;
    for focused in [true, false] {
        app.on_event(Event::Focus(focused));
        app.run(Action::NotifyOutput);
        app.terminal(pane).unwrap().lock().feed(b"new output");
        app.woken();
        assert!(app.tabs[0].output_watch.is_none());
        assert_eq!(app.take_effects().iter().filter(|effect| matches!(effect, Effect::Notify(note) if note.target == Target::Tab(key))).count(), usize::from(!focused));
    }
}

#[test]
fn next_output_watch_ignores_pane_removal_and_disappears_when_the_tab_closes() {
    let mut app = output_watch_app();
    let first = app.focused_pane().unwrap();
    app.run(Action::SplitRight);
    let second = app.focused_pane().unwrap();
    app.terminal(second).unwrap().lock().feed(b"earlier");
    app.run(Action::NotifyOutput);
    app.close_pane(second);
    app.on_timer();
    assert_eq!(app.tabs[0].output_watch, Some(0));
    app.open_default_tab();
    app.terminal(first).unwrap().lock().feed(b"late output");
    app.close_tab(0);
    app.on_timer();
    assert!(!app.take_effects().iter().any(|effect| matches!(effect, Effect::Notify(_))));
}

#[test]
fn notification_dismissal_reports_once_to_the_originating_pane() {
    let mut app = output_watch_app();
    let pane = app.focused_pane().unwrap();
    app.run(Action::SplitRight);
    let focus = app.focused_pane();
    app.terminal(pane).unwrap().lock().feed(b"\x1b]99;i=build:c=1:d=0;Build\x07\x1b]99;i=build:p=body;Done\x07");
    app.woken();
    let note = app.take_effects().into_iter().find_map(|e| if let Effect::Notify(n) = e { Some(n) } else { None }).unwrap();
    for _ in 0..2 { app.on_event(Event::NotificationEnded(note.target, NotificationEnd::Dismissed)); }
    assert_eq!(app.focused_pane(), focus);
    assert_eq!(app.take_effects().iter().filter(|e| matches!(e, Effect::Write { pane: p, bytes, .. } if *p == pane && bytes == b"\x1b]99;i=build:p=close;\x1b\\")).count(), 1);
}

#[test]
fn timeout_preserves_notification_for_activation_or_explicit_dismissal() {
    for outcome in [NotificationEnd::Dismissed, NotificationEnd::Forgotten, NotificationEnd::TimedOut] {
        let mut app = output_watch_app();
        let pane = app.focused_pane().unwrap();
        app.run(Action::SplitRight);
        let other = app.focused_pane();
        app.program_notify(pane, "title".into(), "body".into(), "id".into(), aster_vt::NotificationReports { activation: true, close: true }, false);
        let target = app.take_effects().into_iter().find_map(|e| if let Effect::Notify(n) = e { Some(n.target) } else { None }).unwrap();
        app.on_event(Event::NotificationEnded(target, NotificationEnd::TimedOut));
        assert!(app.take_effects().is_empty());
        assert_eq!(app.focused_pane(), other);
        for _ in 0..2 { app.on_event(Event::NotificationEnded(target, outcome)); }
        for _ in 0..2 { app.on_event(Event::NotificationClicked(target)); }
        let writes: Vec<_> = app.take_effects().into_iter().filter_map(|e| match e {
            Effect::Write { pane: p, bytes, .. } if p == pane => Some(bytes),
            _ => None,
        }).collect();
        match outcome {
            NotificationEnd::TimedOut => {
                assert_eq!(app.focused_pane(), Some(pane));
                assert_eq!(writes, [b"\x1b]99;i=id;\x1b\\".to_vec()]);
            }
            NotificationEnd::Dismissed => {
                assert_eq!(app.focused_pane(), other);
                assert_eq!(writes, [b"\x1b]99;i=id:p=close;\x1b\\".to_vec()]);
            }
            NotificationEnd::Forgotten => {
                assert_eq!(app.focused_pane(), other);
                assert!(writes.is_empty());
            }
        }
    }
}

#[test]
fn notifications_hide_private_context_and_redact_public_content() {
    for private in [false, true] {
        let mut a = output_watch_app();
        let mut config = a.config.clone();
        config.privacy.mask_secrets = crate::config::MaskSecrets::CopiesAndExports;
        config.privacy.secret_patterns = vec!["restricted".into()];
        config.notifications.from_programs = crate::config::ProgramNotifications::Always;
        a.set_config(config);
        if private { a.open_private_tab(); }
        let id = a.focused_pane().unwrap();
        a.panes.get_mut(&id).unwrap().title = Some("restricted label".into());
        a.notify_tab(a.tabs[a.active].key, "Activity", None, Some("restricted detail"));
        a.program_notify(id, "restricted label".into(), "restricted detail".into(), String::new(), Default::default(), false);
        let notes: Vec<_> = a.take_effects().into_iter().filter_map(|e| if let Effect::Notify(n) = e { Some(n) } else { None }).collect();
        assert_eq!(notes.len(), 2);
        for n in notes {
            assert!(!n.body.contains("restricted") && !n.title.contains("restricted"));
            assert_eq!(n.body.contains("detail"), !private);
        }
    }
}

#[test]
fn next_output_watch_ignores_new_and_moved_viewers_but_counts_pending_bytes() {
    for moved in [false, true] {
        for pending in [false, true] {
            let mut app = output_watch_app();
            let source = app.focused_pane().unwrap();
            app.run(Action::NotifyOutput);
            if moved { app.open_viewer_tab("Saved".into(), "earlier"); }
            if pending { app.terminal(source).unwrap().lock().feed(b"x"); }
            app.open_output_in_split();
            assert_eq!(app.tabs.len(), 1);
            let viewer = app.focused_pane().unwrap();
            assert_ne!(source, viewer);
            assert_eq!(app.panes[&viewer].activity_seq, app.terminal(viewer).unwrap().lock().output_seq());
            app.open_default_tab();
            app.on_timer();
            assert_eq!(app.tabs[0].output_watch.is_none(), pending);
            if !pending {
                assert!(!app.take_effects().iter().any(|e| matches!(e, Effect::Notify(_))));
                app.terminal(source).unwrap().lock().feed(b"new");
                app.on_timer();
            }
            assert!(app.tabs[0].output_watch.is_none());
            assert_eq!(app.take_effects().iter().filter(|e| matches!(e, Effect::Notify(_))).count(), 1);
        }
    }
}

#[test]
fn next_output_watch_survives_move_and_undo_without_false_notifications() {
    for undo in [false, true] {
        let mut app = output_watch_app();
        app.config.terminal.undo_close_seconds = 30;
        let first = app.focused_pane().unwrap();
        app.run(Action::SplitRight);
        let second = app.focused_pane().unwrap();
        app.set_pane_pid(second, 123);
        app.terminal(second).unwrap().lock().feed(b"earlier");
        app.run(Action::NotifyOutput);
        app.on_event(Event::Focus(false));
        app.take_effects();
        if undo {
            app.close_user_pane(second);
        } else {
            let mut dest = output_watch_app();
            assert!(app.move_live_pane(second, &mut dest));
        }
        app.woken();
        assert_eq!(app.tabs[0].output_watch, Some(0));
        if undo {
            app.terminal(second).unwrap().lock().feed(b"while closed");
            assert!(app.undo_close());
            app.woken();
            assert!(app.tabs[0].output_watch.is_some());
        }
        assert!(!app.take_effects().iter().any(|e| matches!(e, Effect::Notify(_))));
        app.terminal(first).unwrap().lock().feed(b"now");
        app.woken();
        assert!(app.tabs[0].output_watch.is_none());
        assert_eq!(app.take_effects().iter().filter(|e| matches!(e, Effect::Notify(_))).count(), 1);
    }
}
