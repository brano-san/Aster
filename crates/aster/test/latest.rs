use super::*;

#[test]
fn slow_repository_status_coalesces_to_latest_per_pane() {
    let job = |pane, request| Job { window: request, pane, request, data: request.to_string() };
    let mut checks = Queue::<String, 4>::default();
    checks.submit(job(1, 0));
    let (first, _) = checks.next().unwrap();
    let mut starts = 1;
    for id in 1..=100 {
        checks.submit(job(1, id));
        assert!(checks.next().is_none());
    }
    checks.finish(1, first.request);
    let (last, cancel) = checks.next().unwrap();
    starts += 1;
    assert_eq!((last.window, last.request, last.data.as_str()), (100, 100, "100"));
    assert!(checks.next().is_none());
    checks.finish(1, first.request);
    checks.submit(job(1, 101));
    checks.close(1);
    assert!(cancel.load(Ordering::Acquire));
    checks.finish(1, last.request);
    assert!(checks.next().is_none());
    for id in 2..=10 { checks.submit(job(id, id)); }
    let mut parallel = 0;
    while checks.next().is_some() { parallel += 1; }
    eprintln!("status_requests=101 started={starts} parallel={parallel}");
    assert_eq!((starts, parallel), (2, 4));
}

#[test]
fn executable_requests_wait_for_one_worker_and_replace_stale_words() {
    let mut queue = Queue::<String, 1>::default();
    let job = |pane, request| Job { window: 0, pane, request, data: request.to_string() };
    queue.submit(job(1, 0));
    let (active, _) = queue.next().unwrap();
    for seq in 1..=100 { queue.submit(job(1, seq)); }
    queue.submit(job(2, 1));
    queue.close(2);
    assert!(queue.next().is_none());
    queue.finish(active.pane, active.request);
    assert_eq!(queue.next().unwrap().0.request, 100);
    assert!(queue.next().is_none());
}

#[test]
fn natural_exit_cancels_running_and_waiting_generation() {
    let mut tasks = Tasks::default();
    let queue = |tasks: &mut Tasks| {
        tasks.status.submit(Job { window: 4, pane: 3, request: 5, data: String::new() });
        tasks.suggestions.submit(Job { window: 4, pane: 3, request: 5, data: (7,String::new()) });
    };
    queue(&mut tasks);
    let status = tasks.status.next().unwrap().1;
    let suggestion = tasks.suggestions.next().unwrap().1;
    queue(&mut tasks);
    assert!(!tasks.exit(3, Some(99), 98));
    assert!(!status.load(Ordering::Acquire));
    assert!(tasks.exit(3, Some(99), 99));
    assert!(status.load(Ordering::Acquire) && suggestion.load(Ordering::Acquire));
    tasks.status.finish(3,5);
    tasks.suggestions.finish(3,5);
    assert!(tasks.status.next().is_none() && tasks.suggestions.next().is_none());
    queue(&mut tasks);
    assert!(tasks.status.next().is_some() && tasks.suggestions.next().is_some());
}
