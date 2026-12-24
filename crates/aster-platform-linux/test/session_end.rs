use super::*;
use std::sync::{mpsc, Mutex, PoisonError};

static PROCESS_SIGNALS: Mutex<()> = Mutex::new(());

#[test]
fn a_signal_ends_the_session_once_and_a_hangup_right_after_it_does_not_force_the_exit() {
    let _exclusive = PROCESS_SIGNALS.lock().unwrap_or_else(PoisonError::into_inner);
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let raise = |number| assert_eq!(unsafe { libc::raise(number) }, 0);
    runtime.block_on(async {
        for (limit, second, expected) in [
            (Duration::from_millis(100), Some(libc::SIGHUP), libc::SIGTERM),
            (Duration::from_millis(100), Some(libc::SIGINT), libc::SIGTERM),
            (Duration::from_millis(10), None, libc::SIGTERM),
        ] {
            let signals = Signals::listen().unwrap();
            assert!(signals.0.iter().map(|(number, _)| *number).eq(WATCHED));
            let (tx, rx) = mpsc::channel();
            raise(libc::SIGTERM);
            follow(signals, limit, || { tx.send(0).unwrap(); if let Some(number) = second { raise(number); } }, |number| tx.send(number).unwrap()).await;
            assert_eq!(rx.try_iter().collect::<Vec<_>>(), [0, expected]);
        }
    });
}

#[test]
fn only_a_late_repeated_request_forces_the_exit() {
    let early = REPEAT_AFTER - Duration::from_millis(1);
    for number in [libc::SIGTERM, libc::SIGINT] {
        assert!(!forces_exit(number, Duration::ZERO));
        assert!(!forces_exit(number, early));
        assert!(forces_exit(number, REPEAT_AFTER));
    }
    for elapsed in [Duration::ZERO, early, REPEAT_AFTER, EXIT_LIMIT] { assert!(!forces_exit(libc::SIGHUP, elapsed)); }
}

#[test]
fn a_repeated_request_after_a_second_forces_the_exit_before_the_limit() {
    let _exclusive = PROCESS_SIGNALS.lock().unwrap_or_else(PoisonError::into_inner);
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    runtime.block_on(async {
        let signals = Signals::listen().unwrap();
        let (tx, rx) = mpsc::channel();
        assert_eq!(unsafe { libc::raise(libc::SIGTERM) }, 0);
        let repeat = || {
            std::thread::spawn(|| {
                std::thread::sleep(REPEAT_AFTER);
                assert_eq!(unsafe { libc::raise(libc::SIGINT) }, 0);
            });
        };
        follow(signals, Duration::from_secs(60), repeat, |number| tx.send(number).unwrap()).await;
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), [libc::SIGINT]);
    });
}

#[test]
fn an_ignored_hangup_stays_ignored() {
    unsafe {
        let previous = libc::signal(libc::SIGUSR2, libc::SIG_IGN);
        assert!(ignored(libc::SIGUSR2));
        libc::signal(libc::SIGUSR2, previous);
        assert!(!ignored(libc::SIGUSR2));
    }
}
