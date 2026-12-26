use super::*;
use crate::config::Config;

#[test]
fn cli_lists_panes_reads_the_tail_and_opens_recent_and_tcp_profiles() {
    let profiles = vec![Profile::new("one", "One", "one", &[]), Profile::new("two", "Two", "two", &[])];
    let mut a = App::new(Config::default(), profiles, true, None, Arc::new(|| {}));
    a.open_named_profile("one");
    a.open_named_profile("two");
    assert_eq!(a.cli_recent().iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["two", "one"]);
    assert!(a.open_recent_profile(2));
    let pane = a.focused_pane().unwrap();
    a.terminal(pane).unwrap().lock().feed(b"alpha\r\nbeta");
    let row = a.cli_panes().into_iter().find(|p| p.id == pane).unwrap();
    assert_eq!(row.profile, "One");
    assert_eq!(row.text(Some(1)), "beta");
    assert_eq!(row.text(Some(0)), "");
    assert!(a.cli_quick_connect(Provider::Tcp, "localhost:8080"));
    assert!(!a.cli_quick_connect(Provider::Tcp, "ssh://example.test"));
}

#[test]
fn private_panes_are_absent_from_cli_listing_and_text_lookup() {
    let mut profile = Profile::new("private", "Private", "shell", &[]);
    profile.private = true;
    let mut app = App::new(Config::default(), vec![profile], true, None, Arc::new(|| {}));
    app.open_named_profile("private");
    let private = app.focused_pane().unwrap();
    assert!(app.cli_panes().iter().all(|p| p.id != private));
}

#[test]
fn cli_send_refuses_password_prompts_and_private_echo_unless_forced() {
    let mut a = App::new(Config::default(), vec![Profile::new("one", "One", "shell", &[])], true, None, Arc::new(|| {}));
    a.open_default_tab();
    let pane = a.cli_focused_id().unwrap();
    assert_eq!(a.cli_send_policy(pane, false), Some(false));
    a.terminal(pane).unwrap().lock().feed(b"Password: ");
    assert_eq!(a.cli_send_policy(pane, false), None);
    assert_eq!(a.cli_send_policy(pane, true), Some(true));
    let mut vt = a.terminal(pane).unwrap().lock();
    vt.feed(b"\r\n");
    vt.protect_input(b"test value");
    drop(vt);
    assert_eq!(a.cli_send_policy(pane, false), None);
}

#[test]
fn pane_json_and_splits_use_stable_ids_and_preserve_explicit_arguments() {
    let mut a = App::new(Config::default(), vec![Profile::new("one", "One", "shell", &[])], true, None, Arc::new(|| {}));
    a.open_default_tab();
    let pane = a.cli_focused_id().unwrap();
    a.terminal(pane).unwrap().lock().feed(b"\x1b]1337;SetUserVar=stage=dGVzdA==\x07");
    let row = a.cli_panes().remove(0).json(3, |_| None);
    assert_eq!(row, serde_json::json!({"id":format!("3:{pane}"), "window":3, "tab":a.tabs[0].key, "profile":"One", "title":a.tab_title(0), "process":"shell", "cwd":"", "pid":null, "user_vars":{"stage":"test"}}));
    let args = ["tool".to_owned(), "a b".to_owned(), "".to_owned()];
    let new = a.cli_split(pane,true,Some("One"),&args).unwrap();
    assert_eq!(a.panes[&new].pending.as_ref().unwrap().args, args[1..]);
    assert!(a.cli_focus(pane));
    assert_eq!(a.cli_focused_id(), Some(pane));
}

#[test]
fn masked_cli_tail_preserves_private_key_context() {
    let mut config = Config::default();
    config.privacy.mask_secrets = crate::config::MaskSecrets::CopiesAndExports;
    let mut app = App::new(config, vec![Profile::new("one", "One", "shell", &[])], true, None, Arc::new(|| {}));
    app.open_default_tab();
    let pane = app.cli_panes().pop().unwrap();
    pane.terminal.lock().feed(b"TOKEN=sample\r\n-----BEGIN PRIVATE KEY-----\r\nYWJjZA==");
    assert_eq!(pane.text(Some(1)), "[redacted]");
    assert_eq!(pane.raw_text(Some(1)), "YWJjZA==");
    assert!(pane.text(None).contains("TOKEN=[redacted]"));
    app.open_default_tab();
    let pane = app.cli_panes().pop().unwrap();
    pane.terminal.lock().feed("MIIEvQIBADANBgkqhkiG9w0BAQEFAASC\r\n".repeat(3).as_bytes());
    assert!(!pane.text(None).contains("MIIEvQ"));
}

#[test]
fn private_focus_does_not_name_public_rows_or_saved_layouts() {
    let profile = Profile::new("one", "Public", "shell", &[]);
    let mut a = App::new(Config::default(), vec![profile.clone()], true, None, Arc::new(|| {}));
    a.open_default_tab();
    a.split_with(crate::panes::Side::Right, Profile { private: true, ..profile });
    let focus = a.focused_pane().unwrap();
    a.panes.get_mut(&focus).unwrap().title = Some("sensitive".into());
    let rows = a.cli_panes();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].title, "Public");
    a.save_as_profile(true);
    let saved = a.config.profiles.iter().find(|p| p.layout.is_some()).unwrap();
    assert!(!saved.name.contains("sensitive"));
}

#[test]
fn local_and_restored_remote_viewers_are_private_in_cli() {
    use crate::file_viewer::{Document, SavedFile, Source};
    let mut profile = Profile::new("remote", "Remote", "ssh", &["box"]);
    profile.ssh = Some("box".into());
    let mut a = App::new(Config::default(), vec![profile], true, None, Arc::new(|| {}));
    a.open_default_tab();
    let public = a.focused_pane().unwrap();
    let doc = Arc::new(Document::from_text("\n".repeat(8192), false));
    a.file_view_loaded(Source::Local("blank.txt".into()), Ok(doc.clone()), None, None);
    let local = a.focused_pane().unwrap();
    let remote = a.restore_file_view(&SavedFile::Remote { profile: "remote".into(), host: "box".into(), path: "/blank.txt".into(), transient: None });
    a.tabs.push(crate::app::Tab::new(crate::panes::Node::Leaf(remote), remote));
    a.file_view_loaded(Source::Remote { pane: public, path: "/blank.txt".into() }, Ok(doc), None, Some(remote));
    for id in [local, remote] {
        assert!(a.file_viewers.contains_key(&id));
        assert!(a.panes[&id].profile.private);
        assert!(!a.cli_target(id, false));
    }
    assert_eq!(a.cli_panes().iter().map(|p| p.id).collect::<Vec<_>>(), [public]);
}

#[test]
fn masked_tail_uses_history_checkpoints_and_tracks_reflow_clear_and_alt_screen() {
    let mut config = Config::default();
    config.privacy.mask_secrets = crate::config::MaskSecrets::CopiesAndExports;
    let mut a = App::new(config, vec![Profile::new("one", "One", "shell", &[])], true, None, Arc::new(|| {}));
    a.open_default_tab();
    let pane = a.cli_panes().pop().unwrap();
    pane.terminal.lock().feed(&b"line\r\n".repeat(4096));
    pane.terminal.lock().feed(b"-----BEGIN PRIVATE KEY-----\r\n");
    pane.terminal.lock().feed(&b"YWJjZA==\r\n".repeat(300));
    for _ in 0..2 {
        assert_eq!(pane.text(Some(2)), "[redacted]\n[redacted]");
        let vt = pane.terminal.lock();
        assert!(vt.pem_checkpoint(0).0 >= -256);
    }
    pane.terminal.lock().resize(aster_vt::Size::new(14, 8));
    assert_eq!(pane.text(Some(1)), "[redacted]");
    pane.terminal.lock().feed(b"\x1b[?1049h\x1b[Hplain");
    assert_eq!(pane.text(Some(1)), "plain");
    pane.terminal.lock().feed(b"\x1b[?1049l\x1b[3J\x1b[2J\x1b[Hfresh");
    assert_eq!(pane.text(Some(1)), "fresh");
    assert_eq!(pane.text(Some(0)), "");
}

#[test]
fn rejected_deferred_split_leaves_focus_and_queue_intact() {
    for worktree in [false, true] {
        let mut options = crate::layout_start::Options { worktree, ..Default::default() };
        if !worktree { options.params.insert("project".into(), "default".into()); }
        let mut template = Profile::new("custom:t", "Template", "", &[]);
        template.layout = Some(crate::session::ProfileLayout::Pane { profile: "local:a".into(), cwd: None, options: Box::new(options) });
        let mut app = App::new(Config::default(), vec![Profile::new("local:a", "Shell", "shell", &[]), template], true, None, Arc::new(|| {}));
        app.open_default_tab();
        let target = app.cli_focused_id().unwrap();
        app.open_default_tab();
        let focus = app.cli_focused_id();
        app.take_effects();
        assert_eq!(app.cli_split(target, true, Some("Template"), &[]), None);
        assert_eq!(app.cli_focused_id(), focus);
        assert!(app.overlay.is_none() && app.folder_actions.is_empty() && app.take_effects().is_empty());
    }
}
