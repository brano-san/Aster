use super::*;
use std::io::Cursor;

#[test]
fn framed_queries_return_unicode_results_errors_and_reject_truncation() {
    for response in [Ok("текст\n".repeat(900)), Err("unknown pane".into())] {
        let mut stream = Cursor::new(Vec::new());
        write_request(&mut stream, "rows").unwrap();
        let request_end = stream.position();
        let (commands, _) = mpsc::channel();
        let (queries, incoming) = mpsc::channel::<Query>();
        stream.set_position(0);
        receive_until(&mut stream, &commands, Some(&queries), &|| {
            let query = incoming.try_recv().unwrap();
            assert_eq!(query.request, "rows");
            query.reply.send(response.clone()).unwrap();
        }, Instant::now() + Duration::from_secs(60)).unwrap();
        stream.set_position(request_end);
        assert_eq!(read_reply(&mut stream).map_err(|e| e.to_string()), response);
        stream.get_mut().pop();
        stream.set_position(request_end);
        assert_eq!(read_reply(&mut stream).unwrap_err().kind(), ErrorKind::UnexpectedEof);
    }
}

#[test]
fn eight_instance_workers_release_their_slots_on_drop() {
    let workers = Workers::default();
    let mut active: Vec<_> = (0..8).map(|_| workers.acquire().unwrap()).collect();
    assert!(workers.acquire().is_none());
    active.pop();
    assert!(workers.acquire().is_some());
}

#[test]
fn a_connection_cannot_start_another_read_after_its_absolute_deadline() {
    let mut stream = Timed {
        stream: Cursor::new(b"ab"),
        timeout: |_: &mut Cursor<&[u8;2]>, timeout| { assert!(timeout <= Duration::from_secs(2)); Ok(()) },
        until: Instant::now() + Duration::from_secs(2),
    };
    let mut byte = [0];
    stream.read_exact(&mut byte).unwrap();
    assert_eq!(byte, *b"a");
    stream.until = Instant::now();
    assert_eq!(stream.read(&mut byte).unwrap_err().kind(), ErrorKind::TimedOut);
}

#[test]
fn concurrent_admissions_share_eight_slots() {
    let workers = Workers::default();
    let barrier = std::sync::Barrier::new(24);
    let admitted = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..24).map(|_| scope.spawn(|| {
            barrier.wait();
            let slot = workers.acquire();
            barrier.wait();
            slot.is_some()
        })).collect();
        handles.into_iter().map(|h| usize::from(h.join().unwrap())).sum::<usize>()
    });
    assert_eq!(admitted,8);
    assert!(workers.acquire().is_some());
}

#[test]
fn oversized_reply_is_refused_before_reading_any_payload() {
    let mut header = vec![0];
    header.extend(u64::MAX.to_le_bytes());
    assert_eq!(read_reply(&mut Cursor::new(header)).unwrap_err().kind(), ErrorKind::InvalidData);
}
