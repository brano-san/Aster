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
    assert!(app.take_effects().into_iter().any(|effect| matches!(effect, Effect::Notify(notification) if notification.tab == tab)));
    app.tabs.swap(0, 1);
    app.active = 0;
    app.on_event(Event::NotificationClicked(tab));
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
    assert_eq!(notes[0].tab, tab);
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
        assert_eq!(app.take_effects().iter().filter(|effect| matches!(effect, Effect::Notify(note) if note.tab == key)).count(), usize::from(!focused));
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
