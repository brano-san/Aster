use super::*;

#[test]
fn failed_foreground_probe_can_retry() {
    let (tx, rx) = bounded(1);
    drop(rx);
    let mut probe = Probe { queue: Some(tx), pending: Vec::new() };
    probe.push(1, 100);
    assert_eq!(probe.flush(5, |_| vec![], || |_, _| {}).unwrap_err(), [(1, 100)]);
    let (post, replied) = bounded(2);
    for round in 1..=2 {
        for i in 0..40 { probe.push(round * 100 + i, 200 + i as u32); }
        probe.flush(5, |pids| {
            assert_eq!(pids.len(), 40);
            assert_eq!(pids[39], 239);
            vec![Some((300, "build".to_owned()))]
        }, || {
            let post = post.clone();
            move |id, answers| post.send((id, answers, std::thread::current().id())).unwrap()
        }).unwrap();
    }
    let mut worker = None;
    for round in 1..=2 {
        let (id, replies, thread) = replied.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert_eq!(id, 5);
        assert_eq!(replies.len(), 40);
        assert_eq!(replies[0], (100 * round, 200, Some((300, "build".into()))));
        assert_eq!(replies[39], (100 * round + 39, 239, None));
        assert_eq!(*worker.get_or_insert(thread), thread);
    }
    assert!(replied.try_recv().is_err());
}

#[test]
fn command_answer_visits_only_possible_owners() {
    let mut windows = (0..8).map(|id| (id, 0)).collect::<std::collections::HashMap<_,_>>();
    let mut routes = Routes::default();
    routes.start(1, 2);
    routes.moved(3, 5);
    routes.finish(1, &mut windows, |visits| *visits += 1);
    assert_eq!(windows.values().sum::<i32>(), 1);
    assert_eq!(windows.remove(&2), Some(1));
    routes.start(2, 2);
    routes.moved(2, 5);
    routes.moved(5, 6);
    routes.moved(6, 5);
    windows.remove(&5);
    routes.finish(2, &mut windows, |visits| *visits += 1);
    assert_eq!(windows.values().sum::<i32>(), 1);
    assert_eq!(windows[&6], 1);
    routes.finish(2, &mut windows, |_| panic!());
}

#[test]
fn foreground_results_and_refusals_each_form_one_batch() {
    for success in [true, false] {
        let requests: Requests = (0..64).map(|id| (id, 120 + id as u32)).collect();
        let result = if success { Ok(answers(requests, vec![Some((1, "task".into())); 64])) } else { Err(requests) };
        let mut calls = 0;
        deliver(result, |batch| {
            calls += 1;
            assert_eq!(batch.len(), 64);
            for (request,pid,child) in batch {
                assert_eq!(pid, 120 + request as u32);
                assert_eq!(child.is_some(), success);
            }
        });
        assert_eq!(calls, 1);
    }
}
