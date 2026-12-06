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
        receive(&mut stream, &commands, Some(&queries), &|| {
            let query = incoming.try_recv().unwrap();
            assert_eq!(query.request, "rows");
            query.reply.send(response.clone()).unwrap();
        }).unwrap();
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
