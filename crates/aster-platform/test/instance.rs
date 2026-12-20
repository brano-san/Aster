use super::*;
use std::io::Cursor;

#[test]
fn framed_queries_return_unicode_results_errors_and_reject_truncation() {
    for response in [Ok("текст\n".repeat(900)), Err("unknown pane".into())] {
        let mut stream = Cursor::new(Vec::new());
        write_request(&mut stream, "rows").unwrap();
        let request_end = stream.position();
        let (commands, _) = launch_channel();
        let (queries, incoming) = mpsc::channel::<Query>();
        stream.set_position(0);
        receive_until(&mut stream, &commands, Some(&QuerySink { sender: queries, is_launch: |_| false }), false, &|| {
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
        now: &Instant::now,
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

#[test]
fn fragmented_reply_rechecks_the_deadline_for_header_and_body() {
    struct Fragmented(Cursor<Vec<u8>>);
    impl Read for Fragmented {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = buf.len().min(5);
            self.0.read(&mut buf[..n])
        }
    }
    let bytes = [vec![0], 2u64.to_le_bytes().to_vec(), b"ok".to_vec()].concat();
    let remaining = std::cell::Cell::new(CLIENT_READ_TIMEOUT);
    let count = std::cell::Cell::new(0);
    let result = read_reply_timed(Fragmented(Cursor::new(bytes)), |_, left| {
        assert!(left <= remaining.replace(left));
        count.set(count.get() + 1);
        if count.get() == 3 { return Err(ErrorKind::TimedOut.into()); }
        Ok(())
    });
    assert_eq!(result.unwrap_err().kind(), ErrorKind::TimedOut);
    assert_eq!(count.get(), 3);
}

#[test]
fn delegation_racing_restart_has_exactly_one_owner() {
    fn deliver(sink: &LaunchSink, wake: impl Fn()) -> bool {
        let mut frame = Cursor::new(Vec::new());
        write_frame(&mut frame, "delegated", LAUNCH).unwrap();
        let end = frame.position() as usize;
        frame.set_position(0);
        let result = receive_until(&mut frame, sink, None, false, &wake, Instant::now() + Duration::from_secs(5));
        let ack = &frame.get_ref()[end..];
        assert_eq!(result.is_ok(), ack == [1]);
        result.is_ok()
    }
    let (sink, inbox) = launch_channel();
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        let first = scope.spawn(|| deliver(&sink, || {
            barrier.wait();
            barrier.wait();
        }));
        barrier.wait();
        inbox.pause(true);
        let queued = inbox.messages.try_recv();
        barrier.wait();
        assert!(first.join().unwrap());
        assert_eq!(queued.as_deref(), Ok("delegated"));
        let late = scope.spawn(|| {
            barrier.wait();
            deliver(&sink, || panic!("closed admission woke UI"))
        });
        barrier.wait();
        assert!(!late.join().unwrap());
    });
    assert!(inbox.messages.try_recv().is_err());
    inbox.pause(false);
    assert!(deliver(&sink, || {}));
    assert_eq!(inbox.messages.try_iter().collect::<Vec<_>>(), ["delegated"]);
    inbox.pause(true);
    let mut legacy = Cursor::new(crate::INSTALLATION_QUIT.as_bytes().to_vec());
    receive_until(&mut legacy, &sink, None, false, &|| {}, Instant::now() + Duration::from_secs(5)).unwrap();
    assert_eq!(inbox.messages.try_recv().as_deref(), Ok(crate::INSTALLATION_QUIT));
}

#[test]
fn legacy_launch_is_received_once_without_an_acknowledgement() {
    let (sink, inbox) = launch_channel();
    let mut stream = Cursor::new("legacy 🌿".as_bytes().to_vec());
    let wakes = std::cell::Cell::new(0);
    receive_until(&mut stream, &sink, None, false, &|| wakes.set(wakes.get() + 1), Instant::now() + Duration::from_secs(5)).unwrap();
    assert_eq!(stream.into_inner(), "legacy 🌿".as_bytes());
    assert_eq!(inbox.messages.try_iter().collect::<Vec<_>>(), ["legacy 🌿"]);
    assert_eq!(wakes.get(), 1);
}

#[test]
fn a_closing_instance_tells_the_client_to_start_its_own() {
    let mut stream = Cursor::new(Vec::new());
    write_request(&mut stream, "launch").unwrap();
    let request_end = stream.position();
    stream.set_position(0);
    let (commands, _) = launch_channel();
    let (queries, incoming) = mpsc::channel::<Query>();
    drop(incoming);
    receive_until(&mut stream, &commands, Some(&QuerySink { sender: queries, is_launch: |_| true }), false, &|| {}, Instant::now() + Duration::from_secs(60)).unwrap();
    stream.set_position(request_end);
    assert_eq!(read_reply(&mut stream).unwrap_err().kind(), ErrorKind::ConnectionRefused);
}
