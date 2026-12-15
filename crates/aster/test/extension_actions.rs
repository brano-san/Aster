use super::*;

#[test]
fn extension_quota_counts_capacity_rejects_requests_and_yields_between_sources() {
    let source = Source::default();
    let mut pending = Pending::default();
    for i in 0..MAX_ACTIONS {
        source.push(Action::Write(i.to_string()), false, |s| pending.push("a".into(), s)).unwrap();
    }
    assert_eq!(source.push(Action::Notify("busy".into()), false, |_| panic!()).unwrap_err().code, -32001);
    let other = Source::default();
    other.push(Action::Clipboard(String::with_capacity(MAX_BYTES)), false, |s| pending.push("b".into(), s)).unwrap();
    assert!(other.push(Action::Write("!".into()), false, |_| panic!()).is_err());
    let mut sources = Vec::new();
    assert!(pending.drain(|id, _| sources.push(id.to_owned())));
    assert_eq!(sources.len(), PER_PASS);
    assert_eq!(&sources[..2], ["a", "b"]);
    let mut delivered = PER_PASS;
    while pending.drain(|_, _| delivered += 1) {}
    assert_eq!(delivered, MAX_ACTIONS + 1);
    assert_eq!(source.0.lock().unwrap().bytes, 0);
    assert_eq!(other.0.lock().unwrap().bytes, 0);
}

#[test]
fn only_adjacent_notify_messages_merge_and_drain_rearms_the_source() {
    let source = Source::default();
    let mut pending = Pending::default();
    for (text, merge) in [("one", true), ("two", true), ("request", false), ("last", true)] {
        source.push(Action::Notify(text.into()), merge, |s| pending.push("a".into(), s)).unwrap();
    }
    assert_eq!(pending.0.len(), 1);
    assert_eq!(source.0.lock().unwrap().skipped, 1);
    let mut received = Vec::new();
    assert!(!pending.drain(|_, action| if let Action::Notify(text) = action { received.push(text); }));
    assert_eq!(received, ["two", "request", "last"]);
    source.push(Action::Write("w".into()), false, |s| pending.push("a".into(), s)).unwrap();
    assert_eq!(pending.0.len(), 1);
}
