use super::*;

#[tokio::test]
async fn view_body_checks_eof_without_extending_a_full_result() {
    const LIMIT: usize = 1 << 18;
    for len in [0, 8, 4096, LIMIT - 1, LIMIT, LIMIT + 1, LIMIT * 2] {
        let data = vec![b'x'; len];
        let (header, mut rest) = data.split_at(len.min(8));
        let read = read_body(&mut rest, header, LIMIT).await;
        if len <= LIMIT {
            let bytes = read.unwrap();
            assert_eq!(bytes, data);
            assert!(bytes.capacity() <= LIMIT);
        } else {
            assert_eq!(read, Err(ViewError::Limit(256)));
            assert_eq!(rest.len(), len - LIMIT - 1);
        }
    }
}

#[test]
fn navigation_invalidates_the_previous_sort_by_request_identity() {
    let queue = Arc::new(Queue::default());
    let reads = ReadClient::new(queue.clone());
    let list = |id| reads.submit(id, Request::List { id, paths: vec!["/".to_owned()] }).unwrap();
    let first = list(1);
    let cancel = queue.state.lock().unwrap().lanes[NAVIGATION].current.as_ref().unwrap().1.clone();
    assert!(!queue.navigation_replaced(&cancel));
    let _next = list(2);
    assert!(matches!(first.try_recv(), Err(crossbeam_channel::TryRecvError::Disconnected)));
    assert!(queue.navigation_replaced(&cancel));
}

#[test]
fn pending_documents_keep_order_and_share_path_capacity_with_navigation() {
    let queue = Arc::new(Queue::default());
    let client = ReadClient::new(queue.clone());
    let open = |remote| Request::View { remote, preview: false, target: Some(5) };
    let oversized = String::with_capacity(MAX_PATH_BYTES + 1);
    assert!(client.submit(0, open(oversized)).is_err());
    let mut replies = Vec::new();
    for i in 0..WAITING {
        replies.push(client.submit(i as u64, open(format!("/{i}"))).unwrap());
    }
    assert!(client.submit(99, open("/another".into())).is_err());
    assert!(client.submit(99, Request::List { id: 99, paths: vec![String::with_capacity(MAX_PATH_BYTES)] }).is_err());
    let list = client.submit(99, Request::List { id: 99, paths: Vec::new() }).unwrap();
    let (legacy, receiver) = crossbeam_channel::unbounded();
    queue.fail("offline", &legacy);
    for (i, pending) in replies.into_iter().enumerate() {
        let reply = pending.try_recv().unwrap();
        assert_eq!(reply.id, i as u64);
        assert!(matches!(reply.reply, Reply::Viewed { result: Err(_), target: Some(5), .. }));
    }
    assert!(matches!(list.try_recv().unwrap().reply, Reply::NavigationFailed { id: 99, .. }));
    assert!(receiver.is_empty());
    assert_eq!(queue.state.lock().unwrap().bytes, 0);
    queue.close();
    assert!(client.submit(1, open("/closed".into())).is_err());
}
