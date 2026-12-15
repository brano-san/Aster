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
        atlas: 0, text: text.as_str().into(), stops: Arc::new(ordered(&text, &shape).unwrap()),
    };
    let bounds = Rect::new(0.0, 0.0, 320.0, 30.0);
    for cursor in [0, 6000, text.len()] {
        let window = layout.window(bounds, Some((0, cursor)));
        assert!(window.range.start <= cursor && cursor <= window.range.end);
        assert!(text.get(window.range).is_some());
        assert!(window.layout.stops.len() < 60);
        if cursor == 0 { assert_eq!(window.layout.offset(560.0), 210); }
        let x = window.selection.unwrap().1;
        assert!((0.0..=320.0).contains(&x));
        assert_eq!(window.layout.offset(x), cursor);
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

#[test]
fn failed_ordering_is_cached_until_style_or_text_changes() {
    use aster_gfx::text::{FontMetrics, GlyphBitmap, GlyphKey};
    struct Reversed(usize);
    impl TextBackend for Reversed {
        fn shape(&mut self, _: &str, _: FontStyle, out: &mut ShapedText) {
            self.0 += 1;
            out.glyphs = vec![glyph(2, 0.0), glyph(0, 8.0)];
            out.width = 16.0;
        }
        fn rasterize(&mut self, _: GlyphKey, _: &mut GlyphBitmap) -> bool { false }
        fn metrics(&mut self, _: FontStyle) -> FontMetrics { FontMetrics { ascent: 12.0, descent: 4.0 } }
    }
    let mut g = Gfx::new(Reversed(0), 1024);
    let mut cache = Cache::default();
    let field = Field::Palette(crate::overlay::OverlayKind::Commands);
    let bounds = Rect::new(0.0, 0.0, 320.0, 30.0);
    let mut text = "אב".repeat(1024);
    for px in [12.0, 13.0] {
        let font = FontStyle::new(FontFamily::Ui, px, false);
        assert!(cache.window(&mut g, field, bounds, &text, font, None).is_none());
        let old = cache.last.as_ref().unwrap().stops.clone();
        for _ in 0..5 {
            cache.begin_frame();
            assert!(cache.window(&mut g, field, bounds, &text, font, None).is_none());
            assert!(Arc::ptr_eq(&old, &cache.last.as_ref().unwrap().stops));
        }
        text.push('a');
        assert!(cache.window(&mut g, field, bounds, &text, font, None).is_none());
        assert!(!Arc::ptr_eq(&old, &cache.last.as_ref().unwrap().stops));
    }
    assert_eq!(g.text.0, 4);
}
