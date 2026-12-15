use super::*;

#[test]
fn full_reply_queue_reports_once_and_stops_the_script() {
    let (queue, incoming) = bounded(SLOTS);
    let mut replies = Replies(Some(queue));
    let mut failures = 0;
    for i in 0..SLOTS + 2 { replies.send(vec![i as u8], || failures += 1); }
    assert_eq!(failures, 1);
    assert_eq!(incoming.try_iter().map(|r| r.bytes[0]).collect::<Vec<_>>(), (0..SLOTS as u8).collect::<Vec<_>>());
    assert!(!replies.available());
}
