use super::*;
use aster_vt::{SelectionType, Side, Size};
use std::sync::Arc;

#[test]
fn block_html_resolves_palette_overrides_and_preserves_selected_columns() {
    let mut terminal = Terminal::new(Size::new(6, 2), Default::default(), Arc::new(|_| {}));
    terminal.feed(b"\x1b]4;1;rgb:12/34/56\x07\x1b[31mxAB  z\r\nxCD  z");
    terminal.start_selection(SelectionType::Block, terminal.viewport_point(0, 1), Side::Left);
    terminal.update_selection(terminal.viewport_point(1, 3), Side::Right);
    assert_eq!(selection_html(&terminal, &Palette::LIGHT, &Default::default()), "<pre><span style=\"color:#123456;background-color:#ffffff;font-weight:normal\">AB\nCD</span></pre>");
}

#[test]
fn styled_selection_budget_includes_markup_and_escaping() {
    let mut vt = Terminal::new(Size::new(32, 1), Default::default(), Arc::new(|_| {}));
    vt.feed("界<&>\x1b[1mB".as_bytes());
    vt.select_all();
    let capture = |limit| StyledSelection::capture(&vt, &Palette::LIGHT, &Default::default(), limit);
    let html = capture(4096).unwrap().html();
    assert!(html.contains("界&lt;&amp;&gt;"));
    assert!(html.contains("font-weight:bold"));
    assert!(capture(html.len()-1).is_none());
    assert_eq!(capture(html.len()).unwrap().html(), html);
}
