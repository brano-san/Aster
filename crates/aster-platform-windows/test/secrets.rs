use super::*;

#[test]
fn a_secret_round_trips_through_the_credential_store_and_can_be_removed() {
    let key = format!("test:{}:{}", std::process::id(), "round-trip");
    assert_eq!(get(&key), None);
    assert!(set(&key, "p\u{e4}ss w0rd"), "{}", windows::core::Error::from_thread());
    assert_eq!(get(&key).as_deref(), Some("p\u{e4}ss w0rd"));
    assert!(set(&key, "second"));
    assert_eq!(get(&key).as_deref(), Some("second"));
    delete(&key);
    assert_eq!(get(&key), None);
}

#[test]
fn credential_target_rejects_embedded_nul() {
    assert!(target("prefix\0suffix").is_none());
    assert_eq!(target("prefix").unwrap().last(), Some(&0));
}

#[test]
fn invalid_delete_is_not_confirmed() {
    assert!(!delete("bad\0target"));
}
