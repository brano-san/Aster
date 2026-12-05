use super::*;

#[test]
fn markdown_indexes_unicode_headings_lists_and_literal_code() {
    let Document::Text(doc) = Document::from_text("# Тема\r\n- [пример](docs/a.md)\n```rs\n# текст\n```".into(), true) else { panic!() };
    assert_eq!(doc.len(), 3);
    assert_eq!(doc.line(0), Some((Style::Heading(1), "Тема")));
    assert_eq!(doc.line(1), Some((Style::Bullet, "[пример](docs/a.md)")));
    assert_eq!(doc.line(2), Some((Style::Code, "# текст")));
    assert_eq!(next_link("до [пример](docs/a.md) после"), Some(("до ", "пример", "docs/a.md", " после")));
}

#[test]
fn remote_links_keep_the_originating_session_and_directory() {
    let source = Source::Remote { pane: 17, path: "/docs/index.md".into() };
    assert_eq!(source.relative("photo.jpg"), Source::Remote { pane: 17, path: "/docs/photo.jpg".into() });
    assert_eq!(source.relative("/intro.txt"), Source::Remote { pane: 17, path: "/intro.txt".into() });
}
