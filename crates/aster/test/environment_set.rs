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
    assert_eq!(command_value::<Native>(value, Duration::from_secs(10)).as_deref(), Some("test value"));
    let start = Instant::now();
    assert!(command_value::<Native>(wait, Duration::from_millis(50)).is_none());
    assert!(start.elapsed() < Duration::from_secs(3));
}
