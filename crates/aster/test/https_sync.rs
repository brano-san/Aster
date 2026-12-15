use super::*;
use std::cell::RefCell;

#[test]
fn conditional_updates_report_the_current_etag_after_a_precondition_failure() {
    let methods = RefCell::new(Vec::new());
    let transport = |method: &str, fields: Headers, body: &[u8]| {
        methods.borrow_mut().push(method.to_owned());
        if method == "PUT" {
            assert!(fields.contains(&("If-Match".into(), "\"old\"".into())));
            assert_eq!(body, b"local");
            Ok((412, vec![], vec![]))
        } else { Ok((200, vec![("ETag".into(), "\"new\"".into())], b"remote".to_vec())) }
    };
    assert_eq!(write(&transport, "local", Some("\"old\"")), Err(Issue::HttpConflict(Some("\"new\"".into()))));
    assert_eq!(*methods.borrow(), ["PUT","GET"]);
    assert_eq!(write(&|_, h, _| {
        assert!(h.contains(&("If-None-Match".into(), "*".into())));
        Ok((201, vec![("etag".into(), "\"created\"".into())], vec![]))
    }, "new", None).unwrap().as_deref(), Some("\"created\""));
    assert!(etag(&vec![("etag".into(), "W/\"weak\"".into())]).is_none());
}

#[test]
fn sync_rejections_keep_their_kind_until_display() {
    assert!(matches!(read(&|_, _, _| Ok((200, vec![], vec![255]))), Err(Issue::Encoding)));
    assert!(matches!(read(&|_, _, _| Ok((403, vec![], vec![]))), Err(Issue::Http(403))));
}

#[test]
fn failed_token_clear_is_reported() {
    let result = write_token("https://sync.example/config", String::new(), |_| false, |_, _| unreachable!());
    assert_eq!(result, Err(Issue::CredentialWrite));
}

#[test]
fn automatic_parts_change_does_not_replace_remote() {
    use sync::{Backend, Direction, Part};
    let mut prefs = Preferences { backend: Backend::Https, url: "https://sync.example/config".into(),
        parts: vec![Part::Profiles, Part::Appearance], ..Default::default() };
    let remote = Document { text: String::new(), tag: Some("tag".into()) };
    let baseline = Baseline { tag: remote.tag.clone(), local: "unchanged".into(), target: target(&prefs) };
    assert_eq!(automatic(&remote, Some(&baseline), "changed", &prefs), Direction::Upload);
    prefs.last_synced = 42;
    prefs.automatic = true;
    assert_eq!(automatic(&remote, Some(&baseline), "unchanged", &prefs), Direction::Nothing);
    prefs.name = "another".into();
    assert_eq!(automatic(&remote, Some(&baseline), "changed", &prefs), Direction::Conflict);
    prefs.name.clear();
    prefs.parts.remove(0);
    assert_eq!(automatic(&remote, Some(&baseline), "changed", &prefs), Direction::Conflict);
    let old: Baseline = serde_json::from_str(r#"{"local":"unchanged","tag":"tag"}"#).unwrap();
    assert_eq!(automatic(&remote, Some(&old), "changed", &prefs), Direction::Conflict);
}
