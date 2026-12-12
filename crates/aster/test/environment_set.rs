use super::*;

#[cfg(windows)]
type Native = aster_platform_windows::Windows;
#[cfg(unix)]
type Native = aster_platform_linux::Linux;

#[test]
fn command_values_preserve_spaces_and_respect_the_deadline() {
    #[cfg(windows)]
    let (value, wait) = ("cmd /d /c echo test value", "ping -n 8 127.0.0.1");
    #[cfg(unix)]
    let (value, wait) = ("printf 'test value'", "sleep 8");
    assert_eq!(command_value::<Native>(value, Instant::now() + TIMEOUT).as_deref(), Some("test value"));
    let start = Instant::now();
    assert!(command_value::<Native>(wait, start + Duration::from_millis(50)).is_none());
    assert!(start.elapsed() < Duration::from_secs(3));
}

#[test]
fn values_start_in_parallel_and_share_one_deadline() {
    let mut set = Set::default();
    for name in ["A", "B"] { set.vars.insert(name.into(), Value::Command { command: name.into() }); }
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let rx = std::sync::Arc::new(std::sync::Mutex::new(rx));
    let values = command_values(&set, move |name, deadline| {
        if name == "A" { assert_eq!(rx.lock().unwrap().recv_timeout(Duration::from_secs(2)).ok()?, deadline); }
        else { tx.send(deadline).ok()?; }
        Some(name.into())
    }).unwrap();
    assert_eq!(values["A"], "A");
    assert_eq!(values["B"], "B");
}

#[test]
fn pending_vault_reply_expires_even_if_sender_survives() {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    assert!(receive(rx, Instant::now() + Duration::from_millis(5)).is_none());
    assert!(tx.send(()).is_err());
}
