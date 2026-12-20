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
        Bench::new("gfx/cell_mixed_scripts", |s| script_cells(s, ['A', 'с'])),
        Bench::new("gfx/cell_cyrillic", |s| script_cells(s, ['А', 'с'])),
        Bench::new("gfx/damage", damage),
        Bench::new("gfx/review_damage", |s| frame_damage(s,true)),
        Bench::new("gfx/review_uploads", upload_series),
        Bench::new("gfx/atlas_blocked", atlas_blocked),
        Bench::new("gfx/background", background),
        Bench::new("gfx/damage_sparse_edges", damage_sparse_edges),
        Bench::new("gfx/cell_run_clusters", cell_run_clusters),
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

fn script_cells(scale: Scale, pair: [char; 2]) -> Work {
    let mut gfx = Gfx::new(Mono, 1024);
    let style = FontStyle::new(FontFamily::Mono, 16.0, false);
    let rows = scale.pick(80, 2);
    Work::new(move || {
        gfx.begin(Color::default());
        for row in 0..rows {
            for col in 0..240 {
                gfx.cell((col * 8) as f32, (row * 16 + 12) as f32, pair[col % 2], style, Color::rgb(0xffffff));
            }
        }
        assert_eq!(gfx.dl.instances.len(), rows * 240);
        black_box(&gfx.dl.instances);
    })
}

fn damage(scale: Scale) -> Work { frame_damage(scale,false) }

fn frame_damage(scale: Scale, mixed: bool) -> Work {
    let count = scale.pick(19_200, 80);
    let mut list = DrawList::default();
    let mut frames = aster_gfx::damage::Frames::default();
    for i in 0..count {
        list.rect(Rect::new((i % 240 * 8) as f32, (i / 240 * 16) as f32, 8.0, 16.0), Color::rgb(0x102030));
    }
    list.terminals.push(0..count);
    if mixed { list.rect(Rect::new(0.0,0.0,20.0,1.0),Color::default()); }
    frames.changes(&list, (1920,1280));
    Work::new(move || {
        list.instances[count/2].color ^= 1;
        if mixed { for i in [0,count-1,count] { list.instances[i].color ^= 1; } }
        black_box(frames.changes(&list,(1920,1280)))
    })
}

fn atlas_blocked(scale: Scale) -> Work {
    let mut gfx = Gfx::new(Mono, 512);
    let style = FontStyle::new(FontFamily::Mono, 16.0, false);
    let rect = Rect::new(0.0,0.0,10.0,10.0);
    let pinned = vec![255;511*511*4];
    let data = vec![255; 256*256*4];
    Work::new(move || {
        gfx.begin(Color::default());
        gfx.streamed_image(10,[511,511],&pinned,rect,[0.0,0.0,1.0,1.0]);
        assert_eq!(gfx.dl.instances.len(),1);
        for _ in 0..scale.pick(2000, 8) {
            gfx.cell(0.0, 12.0, 'a', style, Color::default());
            gfx.streamed_image(11, [256,256], &data, rect, [0.0,0.0,1.0,1.0]);
        }
        assert_eq!(gfx.dl.instances.len(), 1);
    })
}

fn background(scale: Scale) -> Work {
    let mut gfx = Gfx::new(Mono, 4096);
    let side = scale.pick(1024, 16);
    let data = vec![255; side * side * 4];
    let mut revision = 0;
    Work::new(move || {
        gfx.reset_atlas();
        gfx.begin(Color::default());
        revision += 1;
        gfx.set_background_image(Some((revision, [side as u32; 2], black_box(&data))));
        gfx.prepare_background_image();
        assert_eq!(gfx.uploads.data.len(), data.len());
    })
}

fn upload_series(scale: Scale) -> Work {
    let side = scale.pick(2048,16);
    let mut gfx = Gfx::new(Mono,2*side as u32);
    let pixels = vec![255;side*side*4];
    let mut key = 0;
    Work::new(move || {
        key ^= 1;
        gfx.begin(Color::default());
        gfx.streamed_image(key,[side as u32;2],black_box(&pixels),Rect::new(0.0,0.0,4.0,4.0),[0.0,0.0,1.0,1.0]);
        assert_eq!(gfx.dl.instances.len(),1);
        gfx.uploads.clear();
    })
}

fn damage_sparse_edges(scale: Scale) -> Work {
    let count = scale.pick(19_200,80);
    let mut list = DrawList::default();
    let mut frames = aster_gfx::damage::Frames::default();
    for i in 0..count {
        list.rect(Rect::new((i%240*8) as f32,(i/240*16) as f32,8.0,16.0),Color::rgb(0x102030));
    }
    list.terminals.push(0..count);
    frames.changes(&list,(1920,1280));
    Work::new(move || {
        for i in [0,count-1] { list.instances[i].color ^= 1; }
        black_box(frames.changes(&list,(1920,1280)))
    })
}

fn cell_run_clusters(scale: Scale) -> Work {
    let mut gfx = Gfx::new(Mono,1024);
    let style = FontStyle::new(FontFamily::Mono,16.0,false);
    let text = "ab".repeat(scale.pick(120,12));
    let origins: Vec<_> = (0..text.len()).map(|i| (i,i as f32*8.0)).collect();
    Work::new(move || {
        gfx.begin(Color::default());
        for i in 0..scale.pick(80,4) {
            gfx.cell_run(&text,&origins,i as f32*16.0+12.0,style,Color::rgb(0xffffff));
        }
        black_box(&gfx.dl.instances);
    })
}
