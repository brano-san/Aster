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

#[test]
fn an_open_update_ends_before_it_collects_more_than_one_batch_of_work() {
    let size = Size::new(200, 60);
    let start = Instant::now();
    let image = "\x1b_Ga=T,f=24,s=1,v=1,i=8,C=1;AQID\x1b\\";
    for (sequence, unit, leads) in [("\x1b[9999b", 9999, &["", image, "\x1b]133;A\x07"][..]), ("\x1b[199b", 199, &["", image, "\x1b]133;A\x07"]), ("\x1b[2J", 188, &["", image]), ("\x1b[?1049h\x1b[?1049l", 376, &[""]), ("\x1b#8", 188, &[""]), ("\x1b[99S", 188, &["", image]), ("\x1b[99T", 188, &[""]), ("\x1b[60L", 188, &["", "\x1b]133;A\x07"]), ("\x1b[60M", 188, &[""]), ("\x1b[P", 4, &["", image]), ("\n", 4, &["", image]), ("a", 4, &["\x1b[4h", "\x1b[20;4h"]), ("\r\t", 4, &[""])] {
        for lead in leads {
            let mut t = Terminal::new(size, Options { scrollback: 10, ..Default::default() }, Arc::new(|_| {}));
            let group = 8;
            let part = format!("{}\x1b[?2026h", sequence.repeat(group));
            t.feed_timed(format!("x\x1b[?2026h{lead}").as_bytes(), false, || start);
            let mut held = 0;
            let mut ended = false;
            crate::command_handler::INPUTS.set(0);
            for _ in 0..crate::osc::WORK_BATCH * 5 / 4 / (unit * group) + 1 {
                let before = crate::command_handler::INPUTS.get();
                t.feed_timed(part.as_bytes(), false, || start);
                assert!(crate::command_handler::INPUTS.get() - before <= crate::osc::WORK_BATCH + 2 * unit * group);
                held += unit * group;
                if crate::command_handler::INPUTS.get() != before || t.parser.sync_bytes_count() + t.batch.text.len() < part.len() {
                    ended = true;
                    held = 0;
                }
                assert!(held < crate::osc::WORK_BATCH + unit * group, "{held} for {sequence:?} after {lead:?}");
            }
            assert!(ended, "{sequence:?} after {lead:?}");
            let before = crate::command_handler::INPUTS.get();
            t.finish_sync();
            assert!(crate::command_handler::INPUTS.get() - before <= crate::osc::WORK_BATCH + unit * group);
        }
    }
}

#[test]
fn updates_that_follow_each_other_are_measured_separately() {
    let start = Instant::now();
    for size in [1, 5, 8192] {
        let mut t = Terminal::new(Size::new(100, 3), Options::default(), Arc::new(|_| {}));
        t.feed_timed(b"\x1b[?2026h", false, || start);
        for frame in 0..700 {
            let mark = char::from(b'a' + (frame % 26) as u8);
            for part in format!("\x1b[H{mark}\x1b[99b\x1b[?2026l\x1b[?2026h\x1b[H-").as_bytes().chunks(size) { t.feed_timed(part, false, || start); }
            assert!(t.sync_deadline().is_some());
            assert_eq!(t.screen_text().trim_end(), mark.to_string().repeat(100), "{frame}");
        }
    }
}

#[test]
fn sequences_that_rewrite_the_whole_screen_count_as_work() {
    let size = Size::new(200, 60);
    for sequence in ["\x1b[J", "\x1b[2J", "\x1b[0;1J", "\x1bc", "\x1b#8", "\x1b[?1049h", "\x1b[?47l", "\x1b[?3h", "\x1b[?25;1047h", "\x1b[?95;1049h", "\x1b[?1049;25l", "\x1b]2;x\x1bc", "\x1bP+x\x1b#8"] {
        let flood = sequence.repeat(1000);
        let end = crate::osc::repeat_batch(flood.as_bytes(), size, false);
        assert_eq!(end, (crate::osc::WORK_BATCH.div_ceil(188)) * sequence.len(), "{sequence:?}");
    }
    for (sequence, unit) in [("\x1b[S", 4), ("\x1b[0T", 4), ("\x1b[;9L", 4), ("\x1b[5M", 16), ("\x1b[5;9M", 16), ("\x1b[99S", 188), ("\x1b[65535T", 188), ("\x1b[;J", 188), ("\x1b[K", 4), ("\x1b[2K", 4), ("\x1b[999X", 4), ("\x1b[999P", 4), ("\x1b[@", 4), ("\x1bM", 4), ("\x1bD", 4), ("\x1bE", 4)] {
        let flood = sequence.repeat(20000);
        assert_eq!(crate::osc::repeat_batch(flood.as_bytes(), size, false), crate::osc::WORK_BATCH.div_ceil(unit) * sequence.len(), "{sequence:?}");
    }
    for sequence in ["\x1b[K", "\x1b[?25h", "\x1b[?2026h", "\x1b[?10490h", "\x1b[49m", "\x1b(c", "\x1b[?996n", "cJ"] {
        let flood = sequence.repeat(1000);
        assert_eq!(crate::osc::repeat_batch(flood.as_bytes(), size, false), flood.len(), "{sequence:?}");
    }
}

#[test]
fn work_counts_from_the_start_of_an_update_in_the_same_read() {
    let start = Instant::now();
    for begin in ["\x1b[?2026h", "\x1b[?02026h", "\x1b[?25;2026h", "\x1b[?2026;25h", "\x1b[?1049;2026h", "\x1b[?9;2026h", "\x1b[?;2026h", "\x1b[?2026:1h", "\x1b[?20\r26h"] {
        let mut t = Terminal::new(Size::new(200, 60), Options { scrollback: 10, ..Default::default() }, Arc::new(|_| {}));
        t.feed_timed(format!("x\x1b[K{begin}").as_bytes(), false, || start);
        assert!(t.sync_deadline().is_some(), "{begin:?}");
        for prefix in ["", "x\x1b[K"] {
            for size in [7, usize::MAX] {
                let mut t = Terminal::new(Size::new(200, 60), Options { scrollback: 10, ..Default::default() }, Arc::new(|_| {}));
                let flood = format!("{prefix}{begin}{}", "\x1b[99S".repeat(crate::osc::WORK_BATCH.div_ceil(188) + 10));
                for part in flood.as_bytes().chunks(size) { t.feed_timed(part, false, || start); }
                assert!(t.sync_deadline().is_none(), "{prefix:?} {begin:?} {size}");
            }
        }
    }
}
