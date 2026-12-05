use super::*;
use aster_ext::{Permission, Permissions};

#[test]
fn rpc_write_and_clipboard_require_their_own_permission() {
    let text = json!({"text":"example"});
    let perms: Permissions = [Permission::PaneWrite].into_iter().collect();
    assert!(matches!(action(&perms, "pane/write", Some(&text)), Ok(Action::Write(_))));
    assert_eq!(action(&perms, "clipboard/set", Some(&text)).unwrap_err().code, -32003);
    let perms = [Permission::ClipboardSet].into_iter().collect();
    assert!(matches!(action(&perms, "clipboard/set", Some(&text)), Ok(Action::Clipboard(_))));
    assert_eq!(action(&perms, "pane/write", Some(&text)).unwrap_err().code, -32003);
    assert!(matches!(action(&Permissions::new(), "notify", Some(&text)), Ok(Action::Notify(_))));
}
