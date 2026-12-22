use super::*;
use std::sync::mpsc;

#[test]
fn a_signal_ends_the_session_once_and_the_next_one_forces_the_exit() {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let raise = |number| assert_eq!(unsafe { libc::raise(number) }, 0);
    runtime.block_on(async {
        for (limit, second, expected) in [
            (Duration::from_secs(60), Some(libc::SIGHUP), libc::SIGHUP),
            (Duration::from_millis(10), None, libc::SIGTERM),
        ] {
            let signals = Signals::listen().unwrap();
            assert!(signals.hangup.is_some());
            let (tx, rx) = mpsc::channel();
            raise(libc::SIGTERM);
            follow(signals, limit, || { tx.send(0).unwrap(); if let Some(number) = second { raise(number); } }, |number| tx.send(number).unwrap()).await;
            assert_eq!(rx.try_iter().collect::<Vec<_>>(), [0, expected]);
        }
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
