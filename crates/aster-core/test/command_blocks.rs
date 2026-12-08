use super::*;
use std::sync::Arc;

#[test]
fn terminal_decorations_share_ruler_geometry_and_respect_disabled_settings() {
    let mut t = Terminal::new(aster_vt::Size::new(30, 8), Default::default(), Arc::new(|_| {}));
    t.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07cmd\r\n\x1b]133;C\x07output\r\n\x1b]133;D;1\x07");
    let pane = Rect::new(0.0, 0.0, 300.0, 100.0);
    let cfg = config::Terminal::default();
    let d = Decorations::new(&t, &cfg, pane, pane, 10.0, 1.0);
    assert_eq!(d.strips, [(Rect::new(0.0, 0.0, 3.0, 20.0), status_color(Some(1)))]);
    assert_ne!(status_color(Some(0)), status_color(Some(1)));
    assert_ne!(status_color(None), status_color(Some(0)));
    assert_eq!(d.ticks.len(), 1);
    assert_eq!(d.ticks[0].rect.y, 18.0);
    assert!(d.header.is_none() && d.chip.is_none());
    let cfg = config::Terminal { command_status_strip: false, sticky_command: false, new_output_chip: false, ..cfg };
    let d = Decorations::new(&t, &cfg, pane, pane, 10.0, 1.0);
    assert!(d.ticks.is_empty() && d.strips.is_empty() && d.header.is_none() && d.chip.is_none());
}
