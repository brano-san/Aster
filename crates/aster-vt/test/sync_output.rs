use super::*;
use crate::{Size, Options};

#[test]
fn scheduled_idle_output_wakes_after_publication_without_more_input() {
    let shared = Arc::new(FairMutex::new(Terminal::new(Size::new(12, 3), Options::default(), Arc::new(|_| {}))));
    let timer = Terminal::feed_live(&shared, b"\x1b[?2026hready", |_,_| {}).unwrap();
    assert_eq!(shared.lock().screen_text(), "");
    let (wake, receiver) = std::sync::mpsc::channel();
    let view = Arc::downgrade(&shared);
    timer.schedule(move || {
        let text = view.upgrade().unwrap().lock().screen_text();
        wake.send(text).unwrap();
    });
    assert_eq!(receiver.recv_timeout(std::time::Duration::from_secs(5)).unwrap(), "ready");
    assert!(shared.lock().sync_deadline().is_none());
}

#[test]
fn synchronized_marks_and_titles_keep_order_across_split_terminators() {
    for len in [1, 2, 1024] {
        let (events, receiver) = std::sync::mpsc::channel();
        let mut t = Terminal::new(Size::new(30, 4), Options::default(), Arc::new(move |event| events.send(event).unwrap()));
        for chunk in b"\x1b[?2026h\x1b]133;A\x1b\\$ \x1b]133;B\x07test\r\n\x1b]133;C\x07out\x1b]2;sample\x07\x1b[?2026hput\r\n\x1b]133;D;0\x07".chunks(len) {
            t.feed(chunk);
        }
        assert_eq!(t.screen_text(), "");
        assert!(receiver.try_recv().is_err());
        for chunk in b"\x1b[?2026l".chunks(len) { t.feed(chunk); }
        assert_eq!(t.latest_command_output().as_deref(), Some("output\n"));
        let events: Vec<_> = receiver.try_iter().collect();
        assert!(matches!(events.as_slice(), [crate::VtEvent::CommandStarted { .. }, crate::VtEvent::Title(title), crate::VtEvent::CommandFinished { .. }] if title == "sample"));
    }
}

#[test]
fn idle_timer_rechecks_deadline_and_session_before_publishing() {
    let new = || Terminal::new(Size::new(12, 3), Options::default(), Arc::new(|_| {}));
    let shared = Arc::new(FairMutex::new(new()));
    let mut timer = Terminal::feed_live(&shared, b"\x1b[?2026hfirst", |_,_| {}).unwrap();
    let mut wakes = 0;
    let due = timer.at();
    timer.at = due - std::time::Duration::from_secs(1);
    assert!(timer.service(Some(timer.at()), || unreachable!()));
    assert_eq!(timer.at(), due);
    let seq = shared.lock().seq();
    assert!(!timer.service(Some(due), || wakes += 1));
    assert_ne!(shared.lock().seq(), seq);
    assert_eq!(shared.lock().screen_text(), "first");
    assert_eq!(wakes, 1);
    let mut old = Terminal::feed_live(&shared, b"\x1b[?2026h", |_,_| {}).unwrap();
    *shared.lock() = new();
    let mut current = Terminal::feed_live(&shared, b"\x1b[?2026hnext", |_,_| {}).unwrap();
    assert!(!old.service(None, || unreachable!()));
    assert_eq!(shared.lock().screen_text(), "");
    assert!(!current.service(None, || wakes += 1));
    assert_eq!(shared.lock().screen_text(), "next");
    assert_eq!(wakes, 2);
}
