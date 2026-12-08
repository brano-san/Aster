use super::*;

#[test]
fn simple_messages_keep_semicolons_and_ignore_numeric_subcommands() {
    let mut notes = Notifications::default();
    for sub in 1..=12 { assert!(notes.parse(format!("9;{sub};42").as_bytes()).is_none()); }
    assert_eq!(notes.parse(b"9;hello;\nworld"), Some(VtEvent::Notify { title: "".into(), body: "hello;world".into(), id: "".into(), report: NotificationReports::default() }));
    assert_eq!(notes.parse(b"777;notify;heading;a;b"), Some(VtEvent::Notify { title: "heading".into(), body: "a;b".into(), id: "".into(), report: NotificationReports::default() }));
    assert_eq!(text("🙂".repeat(1025).as_bytes()), format!("{}…", "🙂".repeat(1023)));
}

#[test]
fn chunks_keep_ids_separate_decode_base64_and_cancel_partial_messages() {
    let mut notes = Notifications::default();
    assert!(notes.parse(b"99;i=one:d=0:a=focus,report;Title").is_none());
    assert!(notes.parse(b"99;i=two:d=0;preamble").is_none());
    assert_eq!(notes.parse(b"99;i=two:p=close;"), Some(VtEvent::CloseNotification("two".into())));
    assert_eq!(notes.parse(b"99;i=one:p=body:e=1;Ym9keQ=="), Some(VtEvent::Notify { title: "Title".into(), body: "body".into(), id: "one".into(), report: NotificationReports { activation: true, close: false } }));
    assert_eq!(notes.parse(b"99;i=two:p=body:d=1;new"), Some(VtEvent::Notify { title: "".into(), body: "new".into(), id: "two".into(), report: NotificationReports::default() }));
    assert!(notes.parse(b"99;i=bad\x07id:a=report;bad").is_none());
}

#[test]
fn report_close_requests_display_the_notification() {
    let mut notes = Notifications::default();
    assert!(matches!(notes.parse(b"99;i=build:c=1;Build finished"), Some(VtEvent::Notify { title, .. }) if title == "Build finished"));
}

#[test]
fn title_only_notification_has_empty_body() {
    assert!(matches!(Notifications::default().parse(b"777;notify;Title"), Some(VtEvent::Notify { title, body, .. }) if title == "Title" && body.is_empty()));
}

#[test]
fn empty_simple_notification_is_ignored() {
    assert_eq!(Notifications::default().parse(b"9;"), None);
}
