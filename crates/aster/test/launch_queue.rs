use super::*;

#[test]
fn startup_and_deferred_launches_preempt_restart_until_delivered() {
    let mut queue = LaunchQueue::default();
    let first = Request { cwd: None, command: Command::Open { dir: "work".into() } };
    let second = Request { cwd: None, command: Command::Paste { text: "pending".into() } };
    queue.deferred.extend([first.encode(), second.encode()]);
    assert_eq!(queue.pause(), Admission::Pending);
    queue.resume();
    assert!(queue.queue_background());
    assert_eq!(queue.pause(), Admission::Pending);
    assert_eq!(queue.startup.take(), Some(first));
    assert!(queue.queue_background());
    assert!(queue.deferred.is_empty());
    assert_eq!(queue.pause(), Admission::Pending);
    queue.resume();
    assert_eq!(queue.startup.take(), Some(second));
    assert_eq!(queue.pause(), Admission::Ready);
    assert!(!queue.queue_background());
    queue.deferred.extend([String::new(), aster_platform::INSTALLATION_QUIT.into()]);
    assert_eq!(queue.pause(), Admission::Quit);
}
