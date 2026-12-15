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
