use super::*;

#[test]
fn failed_open_does_not_consume_next_profile() {
    let mut opens = Requests::default();
    let mut pending = Vec::new();
    let pane = opens.add(3, WindowContent::Pane(3, 5));
    let profile = opens.add(7, WindowContent::Profile(Box::new(Profile::new("local:b", "B", "shell", &[]))));
    let (reply, result) = std::sync::mpsc::channel();
    let forwarded = opens.add(8, WindowContent::Forwarded(aster_platform::instance::Query { request: String::new(), reply }));
    assert_eq!(opens.take(pane).unwrap().reject(&mut pending), 3);
    assert!(opens.take(pane).is_none());
    assert_eq!(opens.take(forwarded).unwrap().reject(&mut pending), 8);
    assert!(result.try_recv().unwrap().is_err());
    assert!(matches!(opens.take(profile).unwrap().content, WindowContent::Profile(p) if p.id == "local:b"));
    assert!(pending.is_empty());
}

#[test]
fn restored_windows_survive_cancellation_and_ignore_unrelated_success() {
    let mut opens = Requests::default();
    let mut pending = Vec::new();
    let saved = WindowState { workspace: Some("saved".into()), ..Default::default() };
    let restore = opens.add(1, WindowContent::Restore(Box::new(saved.clone())));
    let other = opens.add(1, WindowContent::Default);
    assert_eq!(opens.saved().collect::<Vec<_>>(), [&saved]);
    assert!(matches!(opens.take(other).unwrap().content, WindowContent::Default));
    opens.cancel(&mut pending);
    assert_eq!(pending, [saved]);
    assert!(opens.take(restore).is_none());
}
