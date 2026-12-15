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
    assert_eq!(&doc.text[doc.blocks[0].range.clone()], "echo one\r\necho two");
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

#[test]
fn console_snippets_strip_prompts_and_name_the_destination() {
    let profile = crate::profile::Profile::new("local:a","Destination","shell",&[]);
    let mut app = App::new(Default::default(), vec![profile], true, None, Arc::new(|| {}));
    app.open_default_tab();
    let target = app.focused_pane().unwrap();
    let doc = Arc::new(Document::from_text("~~~console\n$ one\noutput\n# two\n> three\nPS C:\\work> four\nresult\n~~~".into(), true));
    app.file_view_from(Source::Local("test.md".into()), Ok(doc), None, None, Some(target));
    let viewer = app.focused_pane().unwrap();
    app.use_code_block(viewer, 0, BlockAction::Run);
    let confirm = app.paste_confirm.as_ref().unwrap();
    assert_eq!(confirm.lines().collect::<Vec<_>>(), ["one", "two", "three", "four"]);
    assert!(confirm.title().contains("Destination"));
    app.panes[&target].terminal.lock().feed(b"\x1b]133;C\x07");
    app.paste_key(Key::Right);
    app.paste_key(Key::Enter);
    assert!(app.panes[&target].queued.is_empty());
}

#[test]
fn block_insert_and_run_reject_private_busy_and_alternate_targets() {
    for state in [0, 1, 2, 3] {
        let profile = crate::profile::Profile::new("local:a","Target","shell",&[]);
        let mut app = App::new(Default::default(), vec![profile], true, None, Arc::new(|| {}));
        app.open_default_tab();
        let target = app.focused_pane().unwrap();
        let doc = Arc::new(Document::from_text("~~~sh\none\n~~~".into(), true));
        app.file_view_from(Source::Local("test.md".into()), Ok(doc), None, None, Some(target));
        let viewer = app.focused_pane().unwrap();
        {
            let mut vt = app.panes[&target].terminal.lock();
            match state {
                0 => vt.feed(b"\x1b[?1049h"),
                1 => vt.feed(b"\x1b]133;C\x07"),
                2 => vt.protect_input(b"test"),
                _ => vt.feed(b"Password: "),
            }
        }
        app.use_code_block(viewer, 0, BlockAction::Run);
        assert!(app.paste_confirm.is_none());
        app.use_code_block(viewer, 0, BlockAction::Insert);
        assert!(app.panes[&target].queued.is_empty());
        assert_eq!(app.focused_pane(), Some(viewer));
    }
}

#[test]
fn plain_viewer_short_lines_use_exact_offsets_and_keep_last_empty_line() {
    for s in ["", "\r\n", "α\r\r\n\n界\r", "a\nb\n"] {
        let Document::Text(doc) = Document::from_text(s.to_owned(), false) else { panic!() };
        let expected: Vec<_> = s.split('\n').map(|s| s.trim_end_matches('\r')).collect();
        let Lines::Plain(starts) = &doc.lines else { panic!() };
        assert_eq!(starts.capacity(), expected.len());
        assert_eq!(doc.len(), expected.len());
        for (i, &text) in expected.iter().enumerate().rev() {
            assert_eq!(doc.line(i), Some((Style::Plain, text)));
        }
        assert_eq!(doc.line(doc.len()), None);
    }
    assert_eq!(std::mem::size_of::<Line>(), 12);
    let Document::Text(doc) = Document::from_text("~~~\na\n~~~\n\n~~~sh\nb\n~~~\n###### t".into(), true) else { panic!() };
    assert_eq!(doc.line(3), Some((Style::Fence(1), "sh")));
    assert_eq!(doc.line(5), Some((Style::Heading(6), "t")));
}
