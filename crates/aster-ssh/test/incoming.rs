use super::*;

#[test]
fn replacing_a_route_revokes_only_its_pending_openings() {
    let incoming = Openings::default();
    incoming.register("0.0.0.0", 22, "first", 1);
    incoming.register("::", 23, "other", 2);
    let (_, _, first) = incoming.target("127.0.0.1", 22).unwrap();
    let (_, _, other) = incoming.target("::1", 23).unwrap();
    let agent = incoming.agent.subscribe();
    incoming.register("0.0.0.0", 22, "new", 3);
    assert!(first.has_changed().is_err());
    let (host, port, current) = incoming.target("127.0.0.1", 22).unwrap();
    assert_eq!((host.as_str(), port), ("new", 3));
    assert!(!current.has_changed().unwrap());
    incoming.remove("0.0.0.0", 22);
    assert!(current.has_changed().is_err());
    assert!(incoming.target("127.0.0.1", 22).is_none());
    assert!(!other.has_changed().unwrap());
    assert!(!agent.has_changed().unwrap());
    incoming.close();
    assert!(agent.has_changed().unwrap());
    assert!(other.has_changed().is_err());
}

#[test]
fn openings_share_a_reusable_limit_until_close() {
    let incoming = Openings::default();
    let slots: Vec<_> = (0..16).map(|_| incoming.slots.try_acquire().unwrap()).collect();
    assert!(incoming.slots.try_acquire().is_err());
    drop(slots);
    assert_eq!(incoming.slots.available_permits(), 16);
    incoming.close();
    assert!(incoming.slots.try_acquire().is_err());
}
