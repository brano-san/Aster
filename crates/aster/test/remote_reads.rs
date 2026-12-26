use super::*;

#[test]
fn preview_lane_restores_the_original_target_and_skips_stale_decoding() {
    let mut next = 0;
    let mut request = sftp::Request::View { remote: "/a".into(), preview: true, target: Some(5) };
    assert_eq!(prepare(&mut request, &mut next), Some(1));
    assert!(matches!(request, sftp::Request::View { target: None, .. }));
    assert_eq!(prepare(&mut request, &mut next), Some(2));
    let failure = FileReply::Viewed { remote: "/a".into(), target: Some(5), result: Err("closed".into()) };
    let mut calls = 0;
    for (id, current) in [(1, true), (2, false), (2, true)] {
        let reply = decode(id, next, current, &failure, || {
            calls += 1;
            FileReply::Viewed { remote: "/a".into(), target: None, result: Err("empty".into()) }
        });
        if let Some(reply) = reply { assert!(matches!(reply, FileReply::Viewed { target: Some(5), .. })); }
    }
    assert_eq!(calls, 1);
    let mut view = sftp::Request::View { remote: "/a".into(), preview: false, target: Some(7) };
    assert_eq!(prepare(&mut view, &mut next), Some(3));
    assert!(matches!(view, sftp::Request::View { target: Some(7), .. }));
    assert_eq!(prepare(&mut sftp::Request::List { id: 45, paths: vec![] }, &mut next), Some(45));
    assert_eq!(prepare(&mut sftp::Request::Cancel { id: 6 }, &mut next), None);
}

#[test]
fn cancelled_read_completes_the_pending_view_without_polling() {
    let (send, tickets) = crossbeam_channel::bounded(2);
    let mut reads = Reads::new(tickets);
    let (held, result) = crossbeam_channel::bounded(1);
    let failure = FileReply::Viewed { remote: "/a".into(), target: Some(5), result: Err("closed".into()) };
    send.send(Ticket { id: 1, result, failure: failure.clone() }).unwrap();
    send.send(Ticket { id: 2, result: crossbeam_channel::bounded(1).1, failure: failure.clone() }).unwrap();
    let mut next = || reads.next(&crossbeam_channel::never(), &crossbeam_channel::never(), &crossbeam_channel::never());
    assert!(matches!(next(), Incoming::Pending));
    assert!(matches!(next(), Incoming::Pending));
    assert!(matches!(next(), Incoming::Read(Update::File(reply)) if reply == failure));
    drop(held);
    assert!(matches!(reads.next(&crossbeam_channel::never(), &crossbeam_channel::never(), &crossbeam_channel::never()), Incoming::Read(Update::File(reply)) if reply == failure));
}

#[test]
fn only_an_accepted_edit_can_open_the_matching_copy() {
    for (active, claim) in [(true, true), (true, false), (false, true)] {
        let mut effects = vec![Effect::Open("other".into())];
        if active { effects.push(Effect::Open("copy".into())); }
        let mut claims = Vec::new();
        let launch = take_open(&mut effects, Path::new("copy"), |accept| { claims.push(accept); claim && accept });
        assert_eq!(claims, [active]);
        assert_eq!(launch, active && claim);
        assert!(matches!(effects.as_slice(), [Effect::Open(path)] if path == "other"));
    }
}

#[test]
fn rejected_launch_discards_only_the_unchanged_copy() {
    let dir = crate::test_dir::TestDir::new("unopened");
    let file = dir.join("copy");
    std::fs::write(&file, "edited").unwrap();
    discard_unopened(&file, std::time::UNIX_EPOCH);
    assert!(file.exists());
    let modified = file.metadata().unwrap().modified().unwrap();
    discard_unopened(&file, modified);
    assert!(!file.exists());
}

pub(crate) fn cancelled(ticket: &Ticket) -> bool {
    matches!(ticket.result.try_recv(), Err(crossbeam_channel::TryRecvError::Disconnected))
}
