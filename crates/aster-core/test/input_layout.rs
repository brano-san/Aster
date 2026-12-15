use super::*;
use aster_gfx::text::{FontFamily, ShapedGlyph};

fn glyph(at: u32, x: f32) -> ShapedGlyph {
    ShapedGlyph { font: 0, id: 0, x, y: 0.0, cluster: at, cluster_x: x }
}

#[test]
fn field_window_tracks_clusters_and_limits_visible_positions() {
    let text = "界".repeat(4096);
    let shape = ShapedText { glyphs: (0..4096).map(|i| glyph(i*3, i as f32 * 8.0)).collect(), width: 32768.0 };
    let layout = Layout {
        field: Field::Palette(crate::overlay::OverlayKind::Commands),
        style: FontStyle::new(FontFamily::Ui, 12.0, false),
        atlas: 0, text: text.as_str().into(), stops: ordered(&text, &shape).unwrap(),
    };
    let bounds = Rect::new(0.0, 0.0, 320.0, 30.0);
    for cursor in [0, 6000, text.len()] {
        let window = layout.window(bounds, Some((0, cursor)));
        assert!(window.range.start <= cursor && cursor <= window.range.end);
        assert!(text.get(window.range).is_some());
        assert!(window.layout.stops.len() < 60);
        let x = window.selection.unwrap().1;
        assert!((0.0..=320.0).contains(&x));
        assert!(window.layout.stops.contains(&(cursor, x)));
    }
}

#[test]
fn unordered_field_uses_whole_shaped_layout() {
    let mut shape = ShapedText { glyphs: vec![glyph(2, 0.0), glyph(0, 8.0)], width: 16.0 };
    assert!(ordered("אב", &shape).is_none());
    shape.glyphs = vec![glyph(0, 0.0), glyph(1, 8.0)];
    assert!(ordered("אב", &shape).is_none());
    shape.glyphs = vec![glyph(0, 0.0), glyph(0, 0.0), glyph(2, 8.0)];
    assert_eq!(ordered("אב", &shape).unwrap(), [(0, 0.0), (2, 8.0), (4, 16.0)]);
}
