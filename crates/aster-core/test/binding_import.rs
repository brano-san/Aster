use super::*;

#[test]
fn empty_or_invalid_import_keeps_explicit_overrides() {
    let mut before = crate::mouse_bindings::Hotkeys::default();
    before.insert(Action::Copy.id(), vec!["Ctrl+A".into()]);
    before.insert(Action::Paste.id(), Vec::new());
    let mut hotkeys = before.clone();
    apply(&mut hotkeys, false, [(&Action::Copy, "unknown-key")].into_iter());
    assert_eq!(hotkeys, before);
}
