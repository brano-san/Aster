use crate::runner::{Bench, Scale, Work};
use aster_gfx::atlas::Atlas;
use aster_gfx::render::{Color, DrawList, Rect};
use aster_gfx::text::{FontFamily, FontMetrics, FontStyle, Gfx, GlyphBitmap, GlyphKey, ShapedGlyph, ShapedText, TextBackend};
use std::hint::black_box;

pub struct Mono;

impl TextBackend for Mono {
    fn shape(&mut self, text: &str, _: FontStyle, out: &mut ShapedText) {
        out.glyphs.clear();
        for (i, (byte, c)) in text.char_indices().enumerate() {
            let x = i as f32 * 8.0;
            out.glyphs.push(ShapedGlyph { font: 0, id: c as u16, x, y: 0.0, cluster: byte as u32, cluster_x: x });
        }
        out.width = out.glyphs.len() as f32 * 8.0;
    }

    fn rasterize(&mut self, _: GlyphKey, out: &mut GlyphBitmap) -> bool {
        *out = GlyphBitmap { left: 0, top: 10, width: 6, height: 10, data: vec![255; 60], color: false };
        true
    }

    fn metrics(&mut self, _: FontStyle) -> FontMetrics {
        FontMetrics { ascent: 12.0, descent: 4.0 }
    }
}

pub fn benchmarks() -> Vec<Bench> {
    vec![
        Bench::new("gfx/atlas_pack", atlas),
        Bench::new("gfx/draw_list", draw),
        Bench::new("gfx/glyph_cache", glyphs),
    ]
}

fn atlas(scale: Scale) -> Work {
    let sizes: Vec<_> = (0..scale.pick(8192, 64) as u32).map(|i| (5 + i % 12, 8 + i * 7 % 15)).collect();
    Work::new(move || {
        let mut atlas = Atlas::new(2048);
        for &(w, h) in black_box(&sizes) {
            black_box(atlas.alloc(w, h).unwrap());
        }
    })
}

fn draw(scale: Scale) -> Work {
    let mut list = DrawList::default();
    let rects: Vec<_> = (0..scale.pick(16_384, 64)).map(|i| Rect::new((i % 128 * 8) as f32, (i / 128 * 16) as f32, 8.0, 16.0)).collect();
    Work::new(move || {
        list.reset(Color::default());
        for &rect in black_box(&rects) {
            list.rect(rect, Color::rgb(0x102030));
            list.glyph(rect, [0.0, 0.0, 0.1, 0.1], Color::rgb(0xabcdef));
        }
        black_box(&list.instances);
    })
}

fn glyphs(scale: Scale) -> Work {
    let mut gfx = Gfx::new(Mono, 1024);
    let style = FontStyle::new(FontFamily::Mono, 16.0, false);
    let cells: Vec<_> = (0..scale.pick(4800, 96)).map(|i| ((i % 120 * 8) as f32, (i / 120 * 16 + 12) as f32, (33 + (i % 94) as u8) as char)).collect();
    Work::new(move || {
        gfx.begin(Color::default());
        for &(x, y, c) in black_box(&cells) { gfx.cell(x, y, c, style, Color::rgb(0xffffff)); }
        assert_eq!(gfx.dl.instances.len(), cells.len());
        black_box(&gfx.dl.instances);
    })
}
