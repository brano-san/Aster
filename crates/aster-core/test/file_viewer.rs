use super::*;

#[test]
fn markdown_indexes_unicode_headings_lists_and_literal_code() {
    let Document::Text(doc) = Document::from_text("# Тема\r\n- [пример](docs/a.md)\n```rs\n# текст\n```".into(), true) else { panic!() };
    assert_eq!(doc.len(), 4);
    assert_eq!(doc.line(0), Some((Style::Heading(1), "Тема")));
    assert_eq!(doc.line(1), Some((Style::Bullet, "[пример](docs/a.md)")));
    assert_eq!(doc.line(2), Some((Style::Fence(0), "rs")));
    assert_eq!(doc.line(3), Some((Style::Code, "# текст")));
    assert_eq!(next_link("до [пример](docs/a.md) после"), Some(("до ", "пример", "docs/a.md", " после")));
}

#[test]
fn remote_links_keep_the_originating_session_and_directory() {
    let source = Source::Remote { pane: 17, path: "/docs/index.md".into() };
    assert_eq!(source.relative("photo.jpg"), Source::Remote { pane: 17, path: "/docs/photo.jpg".into() });
    assert_eq!(source.relative("/intro.txt"), Source::Remote { pane: 17, path: "/intro.txt".into() });
}

#[test]
fn fenced_blocks_classify_shell_languages_and_exclude_delimiter_newlines() {
    for name in ["sh", "bash", "zsh", "fish", "powershell", "pwsh", "console", "shell", "cmd"] { assert!(shell_block(name)); }
    assert!(!shell_block("toml"));
    assert!(!shell_block(""));
    let Document::Text(doc) = Document::from_text("~~~SH demo\r\necho one\r\necho two\r\n~~~".into(), true) else { panic!() };
    assert_eq!(doc.line(0), Some((Style::Fence(0), "SH")));
    assert_eq!(&doc.text[doc.blocks[0].clone()], "echo one\r\necho two");
}

#[test]
fn block_actions_prefer_the_origin_and_check_the_session_at_confirmation() {
    let profile = crate::profile::Profile::new("local:a","A","a",&[]);
    let mut app = App::new(Default::default(), vec![profile.clone()], true, None, Arc::new(|| {}));
    app.open_default_tab();
    let first = app.focused_pane().unwrap();
    app.open_tab(profile);
    let second = app.focused_pane().unwrap();
    let doc = Arc::new(Document::from_text("~~~sh\necho one\n~~~".into(), true));
    app.file_view_from(Source::Local("test.md".into()), Ok(doc), None, None, Some(first));
    let viewer = app.focused_pane().unwrap();
    app.use_code_block(viewer, 0, BlockAction::Copy);
    assert!(app.take_effects().iter().any(|e| matches!(e, Effect::SetClipboard(s) if s == "echo one")));
    app.use_code_block(viewer, 0, BlockAction::Run);
    assert_eq!(app.paste_confirm.as_ref().unwrap().lines().collect::<Vec<_>>(), ["echo one"]);
    app.panes.get_mut(&first).unwrap().generation += 1;
    app.paste_key(Key::Right);
    app.paste_key(Key::Enter);
    assert!(app.panes[&first].queued.is_empty());
    app.use_code_block(viewer, 0, BlockAction::Insert);
    assert_eq!(app.panes[&first].queued, b"echo one");
    app.panes.get_mut(&first).unwrap().exited = Some(None);
    assert_eq!(app.block_target(Some(first)), Some(second));
}
