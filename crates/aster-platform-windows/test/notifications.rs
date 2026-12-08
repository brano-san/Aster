use super::*;

#[test]
fn notification_text_cannot_change_the_xml_structure() {
    assert_eq!(xml_text("<tag>&\0"), "&lt;tag&gt;&amp; ");
}
#[test]
fn toast_timeout_is_distinct_from_confirmed_dismissal() {
    assert_eq!(dismissal(ToastDismissalReason::TimedOut), NotificationEnd::TimedOut);
    assert_eq!(dismissal(ToastDismissalReason::UserCanceled), NotificationEnd::Dismissed);
    assert_eq!(dismissal(ToastDismissalReason::ApplicationHidden), NotificationEnd::Dismissed);
}
