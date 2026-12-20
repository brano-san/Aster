use super::*;

pub struct Mono;

impl TextBackend for Mono {
    fn shape(&mut self, text: &str, _: FontStyle, out: &mut ShapedText) {
        out.glyphs.clear();
        for (i, (b, c)) in text.char_indices().enumerate() {
            out.glyphs.push(ShapedGlyph { font: 0, id: c as u16, x: i as f32 * 10.0, y: 0.0, cluster: b as u32, cluster_x: i as f32 * 10.0 });
        }
        out.width = out.glyphs.len() as f32 * 10.0;
    }
    fn rasterize(&mut self, key: GlyphKey, out: &mut GlyphBitmap) -> bool {
        if key.id == ' ' as u16 {
            return false;
        }
        *out = GlyphBitmap { left: 1, top: 7, width: 6, height: 8, data: vec![255; 48], color: false };
        true
    }
    fn metrics(&mut self, _: FontStyle) -> FontMetrics {
        FontMetrics { ascent: 8.0, descent: 2.0 }
    }
}

fn style() -> FontStyle {
    FontStyle::new(FontFamily::Ui, 12.0, false)
}

#[test]
fn caches_glyphs_and_ellipsizes() {
    let mut g = Gfx::new(Mono, 256);
    g.begin(Color::default());
    assert_eq!(g.text(0.0, 10.0, "ab a", style(), Color::default(), 1000.0), 40.0);
    assert_eq!(g.dl.instances.len(), 3, "space has no quad");
    assert_eq!(g.uploads.rects.len(), 2, "'a' rasterized once");
    g.begin(Color::default());
    let w = g.text(0.0, 10.0, "abcdefgh", style(), Color::default(), 45.0);
    assert_eq!(w, 40.0);
    assert_eq!(g.dl.instances.len(), 4);
}

#[test]
fn caret_math() {
    let mut g = Gfx::new(Mono, 256);
    assert_eq!(g.caret_x("hello", style(), 0), 0.0);
    assert_eq!(g.caret_x("hello", style(), 2), 20.0);
    assert_eq!(g.caret_x("hello", style(), 5), 50.0);
    assert_eq!(g.hit("hello", style(), 23.0), 2);
    assert_eq!(g.hit("hello", style(), 99.0), 5);
    assert_eq!(g.hit("при", style(), 11.0), 2, "byte offsets of multibyte chars");
}

#[test]
fn cell_run_anchors_ligatures_and_combining_marks_to_grid_columns() {
    struct Clusters;
    impl TextBackend for Clusters {
        fn shape(&mut self, text: &str, _: FontStyle, out: &mut ShapedText) {
            assert_eq!(text, "界=>e\u{301}");
            out.glyphs = [(0, 0.0, 0.0), (3, 16.4, 16.4), (5, 34.1, 34.1), (5, 36.1, 34.1)].map(|(cluster, x, cluster_x)| {
                ShapedGlyph { font: 0, id: 1, x, y: 0.0, cluster, cluster_x }
            }).to_vec();
            out.width = 42.4;
        }
        fn rasterize(&mut self, key: GlyphKey, out: &mut GlyphBitmap) -> bool {
            Mono.rasterize(key, out)
        }
        fn metrics(&mut self, style: FontStyle) -> FontMetrics {
            Mono.metrics(style)
        }
    }
    let mut g = Gfx::new(Clusters, 128);
    g.cell_run("界=>e\u{301}", &[(0, 10.0), (3, 30.0), (4, 40.0), (5, 50.0)], 20.0, style(), Color::default());
    assert_eq!(g.dl.instances.iter().map(|i| i.rect[0]).collect::<Vec<_>>(), [11.0, 31.0, 51.0, 53.0]);
}

#[test]
fn glyph_pressure_evicts_the_least_recently_used_shelf() {
    let mut g = Gfx::new(Mono, 21);
    g.begin(Color::default());
    g.text(0.0, 10.0, "abcdef", style(), Color::default(), 1e9);
    let cold = g.dl.instances[3].uv;
    g.uploads.clear();
    g.begin(Color::default());
    g.text(0.0, 10.0, "a", style(), Color::default(), 1e9);
    g.begin(Color::default());
    g.text(0.0, 10.0, "gbca", style(), Color::default(), 1e9);
    assert_eq!(g.dl.instances.len(), 4);
    assert_eq!(g.dl.instances[0].uv, cold);
    assert_eq!(g.uploads.rects.iter().filter(|(s, _)| s.w == 6 && s.h == 8).count(), 1);
}

#[test]
fn all_pinned_glyphs_keep_their_pixels_and_a_deferred_glyph_is_retried() {
    let mut g = Gfx::new(Mono, 16);
    g.begin(Color::default());
    g.text(0.0, 10.0, "abcba", style(), Color::default(), 1e9);
    assert_eq!(g.uploads.rects.len(), 2);
    assert_eq!(g.dl.instances.len(), 4);
    assert_eq!(g.dl.instances[0].uv, g.dl.instances[3].uv);
    assert_eq!(g.dl.instances[1].uv, g.dl.instances[2].uv);
    g.begin(Color::default());
    g.text(0.0, 10.0, "c", style(), Color::default(), 1e9);
    assert_eq!(g.dl.instances.len(), 1);
}

#[test]
fn images_and_procedural_glyphs_share_the_frame_pin_and_reupload_after_eviction() {
    let mut g = Gfx::new(Mono, 16);
    let image = Rect::new(0.0, 0.0, 6.0, 8.0);
    g.add_image(7, 6, 8, vec![9; 6 * 8 * 4]);
    g.begin(Color::default());
    assert!(g.image(7, image));
    assert!(g.cell_box(0.0, 0.0, '─', 6, 8, Color::default()));
    for _ in 0..2 {
        g.begin(Color::default());
        g.uploads.clear();
        assert!(g.cell_box(0.0, 0.0, '─', 6, 8, Color::default()));
        assert!(g.image(7, image));
        g.text(0.0, 10.0, "x", style(), Color::default(), 1e9);
        assert_eq!(g.dl.instances.len(), 2);
        assert!(g.uploads.rects.is_empty());
    }
    g.begin(Color::default());
    g.text(0.0, 10.0, "xy", style(), Color::default(), 1e9);
    assert_eq!(g.dl.instances.len(), 2);
    assert!(!g.image(7, image));
    g.begin(Color::default());
    g.uploads.clear();
    assert!(g.image(7, image));
    assert!(g.cell_box(0.0, 0.0, '─', 6, 8, Color::default()));
    let bitmaps: Vec<_> = g.uploads.rects.iter().filter(|(s, _)| s.w == 6 && s.h == 8).collect();
    assert_eq!(bitmaps.len(), 2);
    assert_eq!(&g.uploads.data[bitmaps[0].1..bitmaps[0].1 + 6 * 8 * 4], &[9; 6 * 8 * 4]);
}

#[test]
fn a_replaced_background_reserves_atlas_space_before_glyphs_and_uses_full_texels() {
    let mut g = Gfx::new(Mono, 20);
    g.begin(Color::default());
    g.set_background_image(Some((1, [10, 10], &[255; 400])));
    g.prepare_background_image();
    assert!(g.atlas.alloc(19, 8).is_some());
    let shared = g.atlas.alloc(3, 3).unwrap();
    assert_eq!(shared.y, 0);
    g.begin(Color::default());
    g.uploads.clear();
    g.set_background_image(Some((2, [10, 10], &[200; 400])));
    g.prepare_background_image();
    let (slot, offset) = g.uploads.rects.last().unwrap();
    assert_eq!((slot.w, slot.h), (10, 10));
    assert_eq!(&g.uploads.data[*offset..], &[200; 400]);
    g.draw_background_image(Rect::new(0.0, 0.0, 20.0, 20.0), Some([10.0, 10.0]), 128);
    assert_eq!(g.dl.instances[0].uv, [0.0, 0.0, 0.5, 0.5]);
    assert_eq!((g.dl.instances[0].radius, g.dl.instances[0].border), (10.0, 10.0));
}

struct Emoji;

impl TextBackend for Emoji {
    fn shape(&mut self, text: &str, s: FontStyle, out: &mut ShapedText) {
        Mono.shape(text, s, out)
    }
    fn rasterize(&mut self, key: GlyphKey, out: &mut GlyphBitmap) -> bool {
        match key.id {
            0x263A => *out = GlyphBitmap { left: 0, top: 8, width: 2, height: 2, data: [10, 20, 30, 255].repeat(4), color: true },
            0x2639 => *out = GlyphBitmap { left: 0, top: 8, width: 2, height: 2, data: vec![255; 4], color: true },
            _ => *out = GlyphBitmap { left: 0, top: 8, width: 2, height: 2, data: vec![200; 4], color: false },
        }
        true
    }
    fn metrics(&mut self, _: FontStyle) -> FontMetrics {
        FontMetrics { ascent: 8.0, descent: 2.0 }
    }
}

#[test]
fn colour_glyphs_keep_their_colours_and_follow_only_the_text_alpha() {
    let mut g = Gfx::new(Emoji, 256);
    g.begin(Color::default());
    g.text(0.0, 10.0, "a\u{263A}", style(), Color::rgb(0x112233).alpha(0x80), 1000.0);
    let kinds: Vec<u32> = g.dl.instances.iter().map(|i| i.kind).collect();
    assert_eq!(kinds, [crate::render::kind::GLYPH, crate::render::kind::IMAGE]);
    assert_eq!(g.dl.instances[1].color >> 24, 0x80, "the emoji fades with the text but is not tinted");
    let emoji_upload = &g.uploads.data[g.uploads.rects[1].1..g.uploads.rects[1].1 + 16];
    assert_eq!(emoji_upload, [10, 20, 30, 255].repeat(4).as_slice(), "the colour pixels go to the atlas as they are");
    assert_eq!(&g.uploads.data[..4], [200, 200, 200, 200], "a plain glyph is still a tinted mask");
}

#[test]
fn a_colour_glyph_with_short_pixel_data_is_dropped_instead_of_corrupting_the_atlas() {
    let mut g = Gfx::new(Emoji, 256);
    g.begin(Color::default());
    g.text(0.0, 10.0, "\u{2639}b", style(), Color::default(), 1000.0);
    assert_eq!(g.dl.instances.len(), 1, "only the plain glyph is drawn");
    assert_eq!(g.uploads.data.len(), 16);
}

#[test]
fn cell_cache_separates_common_script_pairs() {
    let mut gfx = Gfx::new(Mono, 128);
    let mut reference = Gfx::new(Mono, 128);
    for (pass, bold) in [false, true, true, false].into_iter().enumerate() {
        let style = FontStyle::new(FontFamily::Mono, 16.0, bold);
        for g in [&mut gfx, &mut reference] {
            if pass == 2 { g.reset_atlas(); }
            g.begin(Color::default());
        }
        for (a, b) in [('A', '\u{0441}'), ('0', '\u{0430}')] {
            assert_ne!(cell_index(a, style), cell_index(b, style));
            for c in [a, b, a, b] {
                let x = gfx.dl.instances.len() as f32 * 8.0;
                gfx.cell(x, 12.0, c, style, Color::default());
                reference.cell_run(c.encode_utf8(&mut [0; 4]), &[(0, x)], 12.0, style, Color::default());
            }
            for c in [a, b] { assert_eq!(gfx.cells[cell_index(c, style)].unwrap().c, c); }
        }
        assert_eq!(gfx.dl.instances, reference.dl.instances);
        assert_eq!(gfx.uploads.rects, reference.uploads.rects);
    }
}

#[test]
fn cached_cells_draw_the_same_quads_and_uploads_as_shaped_cells_under_atlas_pressure() {
    let mono = FontStyle::new(FontFamily::Mono, 12.0, false);
    let bold = FontStyle::new(FontFamily::Mono, 12.0, true);
    let (mut cached, mut shaped) = (Gfx::new(Mono, 24), Gfx::new(Mono, 24));
    let frames = ["abab", "aaaa", "cdab", "efgh", "a a", "hgfe", "abcd", "dcba"];
    for (n, text) in frames.iter().enumerate() {
        for g in [&mut cached, &mut shaped] {
            g.begin(Color::default());
            g.uploads.clear();
        }
        for (i, c) in text.chars().enumerate() {
            let x = i as f32 * 9.0 + [0.0, 0.25, 0.5, 0.0][(i + n) % 4];
            let style = if (i + n) % 3 == 0 { bold } else { mono };
            let color = Color(0xFF00_0000 | i as u32);
            cached.cell(x, 10.0, c, style, color);
            let mut buf = [0u8; 4];
            shaped.cell_run(c.encode_utf8(&mut buf), &[(0, x)], 10.0, style, color);
        }
        assert_eq!(cached.dl.instances, shaped.dl.instances, "frame {n}");
        assert_eq!(cached.uploads.rects, shaped.uploads.rects, "frame {n}");
    }
}

#[test]
fn cached_cells_upload_again_after_an_atlas_reset_and_a_ui_font_change() {
    struct Family(u16);
    impl TextBackend for Family {
        fn shape(&mut self, text: &str, style: FontStyle, out: &mut ShapedText) {
            Mono.shape(text, style, out);
            for g in &mut out.glyphs {
                g.id += self.0;
            }
        }
        fn rasterize(&mut self, key: GlyphKey, out: &mut GlyphBitmap) -> bool {
            Mono.rasterize(key, out)
        }
        fn metrics(&mut self, style: FontStyle) -> FontMetrics {
            Mono.metrics(style)
        }
        fn set_ui_family(&mut self, name: &str) -> bool {
            self.0 = name.len() as u16 * 100;
            true
        }
    }
    let mut g = Gfx::new(Family(0), 256);
    g.begin(Color::default());
    g.cell(0.0, 10.0, 'a', style(), Color::default());
    g.cell(10.0, 10.0, 'a', style(), Color::default());
    assert_eq!(g.uploads.rects.len(), 1);
    assert_eq!(g.dl.instances[0].uv, g.dl.instances[1].uv);
    g.reset_atlas();
    g.begin(Color::default());
    g.cell(0.0, 10.0, 'a', style(), Color::default());
    assert_eq!(g.uploads.rects.len(), 1);
    g.uploads.clear();
    g.set_ui_family("Other");
    g.begin(Color::default());
    g.cell(0.0, 10.0, 'a', style(), Color::default());
    assert_eq!(g.uploads.rects.len(), 1, "the new family's glyph is rasterized");
    let fresh = g.dl.instances[0].uv;
    g.begin(Color::default());
    g.uploads.clear();
    g.cell(0.0, 10.0, 'a', style(), Color::default());
    assert!(g.uploads.rects.is_empty());
    assert_eq!(g.dl.instances[0].uv, fresh);
}

#[test]
fn variation_change_rasterizes_reused_glyph_id_again() {
    let mut g = Gfx::new(Mono, 128);
    for weight in [400.0, 650.0] {
        let plan = crate::font_plan::FontPlan { variations: vec![(*b"wght", weight)], ..Default::default() };
        g.set_terminal_plan(&std::sync::Arc::new(plan));
        g.begin(Color::default());
        g.text(0.0, 10.0, "a", style(), Color::default(), 100.0);
        assert_eq!(g.uploads.rects.len(), 1);
        g.uploads.clear();
    }
}

#[test]
fn retained_cropped_image_blocks_shelf_eviction() {
    let mut g = Gfx::new(Mono, 16);
    g.begin(Color::default());
    g.streamed_image(42, [15,15], &[255;900], Rect::new(0.0,0.0,10.0,10.0), [0.0,0.5,1.0,1.0]);
    let retained = g.dl.instances.clone();
    g.begin(Color::default());
    g.retain_instances(retained.iter());
    g.text(0.0, 10.0, "a", style(), Color::default(), 100.0);
    assert!(g.images[&42].slot.is_some());
}

#[test]
fn invalid_image_lengths_and_empty_stream_slots_are_not_uploaded() {
    let mut g = Gfx::new(Mono, 16);
    let r = Rect::new(0.0,0.0,8.0,8.0);
    g.streamed_image(1,[2,2], &[0;4], r, [0.0,0.0,1.0,1.0]);
    assert!(g.uploads.rects.is_empty());
    g.add_image(2,u32::MAX,u32::MAX,Vec::new());
    assert!(!g.has_image(2));
    g.streamed_image(3,[2,2], &[0;16], r, [0.0,0.0,1.0,1.0]);
    g.reset_atlas();
    assert!(!g.image(3,r));
    assert!(g.uploads.rects.is_empty());
}

#[test]
fn caches_bound_long_runs_and_missing_glyphs_inside_a_frame() {
    let mut g = Gfx::new(Mono, 128);
    let prefix = "a".repeat(4096);
    for i in 0..512 { g.measure(&format!("{prefix}{i}"), style()); }
    assert!(g.shapes.len() < 512);
    for size_q in 0..20000 {
        g.text(0.0,10.0," ",FontStyle { size_q, ..style() },Color::default(),100.0);
    }
    assert!(g.glyphs.len() <= 16384);
    assert_eq!(g.text(0.0,10.0,&prefix,style(),Color::default(),45.0),40.0);
}

#[test]
fn large_upload_storage_is_released_after_submission_and_small_frames_reuse_space() {
    let mut uploads = Uploads { data: vec![0; 4*2000*2000*4], ..Default::default() };
    uploads.clear();
    assert_eq!(uploads.data.capacity(), 0);
    uploads.data.extend_from_slice(&[42;4096]);
    let small = uploads.data.capacity();
    uploads.clear();
    assert_eq!(uploads.data.capacity(), small);
    assert!(uploads.data.is_empty());
}

#[test]
fn blocked_glyph_rasterizes_once_then_retries_on_the_next_frame() {
    struct Count(usize);
    impl TextBackend for Count {
        fn shape(&mut self, text: &str, style: FontStyle, out: &mut ShapedText) { Mono.shape(text,style,out); }
        fn metrics(&mut self, style: FontStyle) -> FontMetrics { Mono.metrics(style) }
        fn rasterize(&mut self, key: GlyphKey, out: &mut GlyphBitmap) -> bool {
            self.0 += 1;
            Mono.rasterize(key,out)
        }
    }
    let mut g = Gfx::new(Count(0),32);
    g.begin(Color::default());
    g.add_image(1,31,31,vec![255;31*31*4]);
    let r = Rect::new(0.0,0.0,4.0,4.0);
    assert!(g.image(1,r));
    for _ in 0..100 {
        g.cell(0.0,8.0,'A',style(),Color::default());
        g.streamed_image(2,[4,4],&[255;64],r,[0.0,0.0,1.0,1.0]);
    }
    assert_eq!(g.text.0,1);
    assert_eq!(g.glyph_deferrals(), 100);
    assert_eq!(g.dl.instances.len(),1);
    g.begin(Color::default());
    g.cell(0.0,8.0,'A',style(),Color::default());
    g.streamed_image(2,[4,4],&[255;64],r,[0.0,0.0,1.0,1.0]);
    assert_eq!(g.text.0,2);
    assert_eq!(g.glyph_deferrals(), 100);
    assert_eq!(g.dl.instances.len(),2);
}

#[test]
fn missing_and_oversized_glyphs_do_not_request_retries() {
    let mut g = Gfx::new(Mono, 8);
    g.begin(Color::default());
    for c in [' ', 'A', 'A'] { g.cell(0.0, 8.0, c, style(), Color::default()); }
    assert!(g.dl.instances.is_empty());
    assert_eq!(g.glyph_deferrals(), 0);
}

#[test]
fn atlas_failures_expire_on_reset_and_are_bounded_by_key_and_size() {
    let mut g = Gfx::new(Mono,32);
    g.begin(Color::default());
    let r = Rect::new(0.0,0.0,4.0,4.0);
    for key in 0..BLOCKED_LIMIT as u64 + 20 {
        g.streamed_image(key,[32,1],&[255;128],r,[0.0,0.0,1.0,1.0]);
    }
    assert_eq!(g.blocked.len(),BLOCKED_LIMIT);
    g.streamed_image(0,[4,4],&[255;64],r,[0.0,0.0,1.0,1.0]);
    assert_eq!(g.dl.instances.len(),1);
    g.reset_atlas();
    assert!(g.blocked.is_empty());
}

#[test]
fn viewer_large_image_fits_atlas_with_padding() {
    for (w,h) in [(4095,32), (4096,32), (6000,40), (32,4095), (32,4096), (40,6000)] {
        let mut g = Gfx::new(Mono,4096);
        let rect = Rect::new(0.0,0.0,600.0,400.0);
        g.add_image(9,w,h,vec![101;w as usize*h as usize*4]);
        for _ in 0..2 {
            g.begin(Color::default());
            g.cell(0.0,8.0,'A',style(),Color::default());
            assert!(g.image(9,rect),"{w}x{h}");
            assert_eq!(g.image_size(9),Some((w,h)));
            assert_eq!(g.dl.instances.last().unwrap().kind,kind::IMAGE);
            let (slot,offset) = *g.uploads.rects.last().unwrap();
            assert!(slot.y >= 9 && slot.x + slot.w < 4096 && slot.y + slot.h < 4096);
            assert_eq!(g.uploads.data.len() - offset,(slot.w*slot.h*4) as usize);
            assert!(g.uploads.data[offset..].iter().all(|&b| b == 101));
            assert!((slot.w*h).abs_diff(slot.h*w) <= w.max(h));
            g.reset_atlas();
        }
    }
}

#[test]
fn scaled_upload_samples_the_source_preserves_pins_and_retries_full_atlas() {
    let mut g = Gfx::new(Mono,16);
    let r = Rect::new(0.0,0.0,12.0,12.0);
    g.begin(Color::default());
    g.add_image(1,15,15,vec![255;15*15*4]);
    g.add_image(2,32,32,(0..32).flat_map(|i| [i;32*4]).collect());
    assert!(g.image(1,r));
    assert!(!g.image(2,r));
    g.begin(Color::default());
    assert!(g.image(2,r));
    let (slot,offset) = *g.uploads.rects.last().unwrap();
    assert_eq!((slot.w,slot.h),(15,15));
    assert_eq!((g.uploads.data[offset],*g.uploads.data.last().unwrap()),(1,30));
    g.begin(Color::default());
    g.uploads.clear();
    assert!(g.image(2,r));
    assert!(g.uploads.rects.is_empty());
}

#[test]
fn tall_viewer_image_leaves_space_for_later_chrome() {
    let mut g = Gfx::new(Mono,512);
    g.begin(Color::default());
    g.add_image(1,511,511,vec![255;511*511*4]);
    assert!(g.image(1,Rect::new(0.0,0.0,500.0,500.0)));
    g.cell(0.0,8.0,'A',style(),Color::default());
    assert_eq!(g.dl.instances.len(),2);
}

#[test]
fn round1_atlas_keeps_glyph_room_after_multiple_images() {
    let rect = Rect::new(0.0,0.0,512.0,512.0);
    for (first,second) in [(31,[512,480]),(15,[512,496]),(255,[511,255])] {
        let mut g = Gfx::new(Mono,512);
        g.begin(Color::default());
        g.add_image(1,511,first,vec![255;(511*first*4) as usize]);
        g.add_image(2,second[0],second[1],vec![255;(second[0]*second[1]*4) as usize]);
        assert!(g.image(1,rect));
        assert!(g.image(2,rect));
        g.cell(0.0,8.0,'A',style(),Color::default());
        assert_eq!(g.dl.instances.len(),3,"{first}");
    }
}

#[test]
fn round1_atlas_uses_shelf_tails_and_reuses_resident_slots() {
    let mut g = Gfx::new(Mono,512);
    let r = Rect::new(0.0,0.0,256.0,512.0);
    for k in 1..=2 { g.add_image(k,255,511,vec![255;255*511*4]); }
    for frame in 0..2 {
        g.begin(Color::default());
        g.uploads.clear();
        for k in 1..=2 {
            assert!(g.image(k,r));
            let s = g.images[&k].slot.unwrap();
            assert_eq!((s.w,s.h),(247,495));
        }
        assert_eq!(g.dl.instances.len(),2);
        if frame > 0 { assert!(g.uploads.rects.is_empty()); }
    }
}

#[test]
fn round1_atlas_second_viewer_recovers_after_neighbor_closes() {
    let rect = Rect::new(0.0,0.0,512.0,512.0);
    for (first,second) in [(512,128),(256,256),(256,257),(512,400)] {
        let mut g = Gfx::new(Mono,512);
        g.add_image(1,first,first,vec![1;(first*first*4) as usize]);
        g.add_image(2,second,second,vec![2;(second*second*4) as usize]);
        for _ in 0..2 {
            g.begin(Color::default());
            assert!(g.image(1,rect));
            assert!(g.image(2,rect));
            assert_eq!(g.dl.instances.len(),2);
            assert!(g.images[&2].slot.unwrap().h < second);
        }
        g.remove_image(1);
        for frame in 0..2 {
            g.begin(Color::default());
            g.uploads.clear();
            assert!(g.image(2,rect));
            let s = g.images[&2].slot.unwrap();
            assert_eq!((s.w,s.h),(second,second));
            if frame > 0 { assert!(g.uploads.rects.is_empty()); }
            else { assert_eq!(g.uploads.rects.last().unwrap().0,s); }
        }
    }
}

#[test]
fn evicted_image_preserves_clear_border() {
    let mut g = Gfx::new(Mono, 1024);
    let rect = Rect::new(0.0, 0.0, 10.0, 10.0);
    let crop = [0.0, 0.0, 1.0, 1.0];
    let neighbor = vec![71; 1023 * 31 * 4];
    g.begin(Color::default());
    g.streamed_image(1, [1023, 31], &neighbor, rect, crop);
    g.streamed_image(2, [900, 600], &vec![13; 900 * 600 * 4], rect, crop);
    let mut atlas = vec![19; 1024 * 1024 * 4];
    let apply = |atlas: &mut [u8], slot: Slot, bytes: &[u8]| {
        let width = slot.w as usize * 4;
        for row in 0..slot.h as usize {
            let start = ((slot.y as usize + row) * 1024 + slot.x as usize) * 4;
            atlas[start..start + width].copy_from_slice(&bytes[row * width..][..width]);
        }
    };
    for &(slot, offset) in &g.uploads.rects { apply(&mut atlas, slot, &g.uploads.data[offset..]); }
    for (key, height, count) in [(3, 512, 1), (4, 650, 2)] {
        g.uploads.clear();
        g.begin(Color::default());
        g.streamed_image(1, [1023, 31], &neighbor, rect, crop);
        let old = g.resident_slot(key - 1).unwrap();
        let pixels = (0..512 * height * 4).map(|i| (i % 251) as u8).collect::<Vec<_>>();
        g.streamed_image(key, [512, height], &pixels, rect, crop);
        let slot = g.resident_slot(key).unwrap();
        assert_eq!(slot.y, 32);
        let mut expected = atlas.clone();
        let clear = Slot { x: 0, y: old.y, w: 1024, h: old.h + 1 };
        apply(&mut expected, clear, &vec![0; (clear.w * clear.h * 4) as usize]);
        apply(&mut expected, slot, &pixels);
        for &(area, offset) in &g.uploads.rects { apply(&mut atlas, area, &g.uploads.data[offset..]); }
        assert!(atlas == expected);
        assert_eq!(g.uploads.rects.len(), count);
    }
}

#[test]
fn round1_uploads_reuse_large_storage_until_small_frames() {
    let mut g = Gfx::new(Mono,4096);
    let pixels = vec![255;2048*2048*4];
    let mut growth = 0;
    for frame in 0..123 {
        g.begin(Color::default());
        let before = g.uploads.data.capacity();
        g.streamed_image(frame%2,[2048;2],&pixels,Rect::new(0.0,0.0,4.0,4.0),[0.0,0.0,1.0,1.0]);
        assert_eq!(g.dl.instances.len(),1);
        if frame > 0 { assert_eq!((g.uploads.data.len(), g.uploads.rects.len()), (33_570_816, 1)); }
        if frame >= 3 && before < g.uploads.data.capacity() { growth += 1; }
        g.uploads.clear();
    }
    assert_eq!(growth,0);
    assert!((33_570_816..=128*1024*1024).contains(&g.uploads.data.capacity()));
    for _ in 0..3 {
        g.uploads.data.extend_from_slice(&[0;4096]);
        g.uploads.clear();
    }
    assert_eq!(g.uploads.data.capacity(),0);
}

#[test]
fn round1_uploads_idle_release_preserves_pending_data() {
    let mut uploads = Uploads::default();
    for _ in 0..2 {
        uploads.data.resize(17*1024*1024,3);
        uploads.release_idle();
        assert_eq!(uploads.data.len(),17*1024*1024);
        uploads.clear();
    }
    assert!(uploads.data.capacity() > 0);
    uploads.release_idle();
    assert_eq!(uploads.data.capacity(),0);
}

#[test]
fn total_full_stream_matches_registered_uv_and_reuploads_without_owning_pixels() {
    let source = vec![47;2048*2048*4];
    let rect = Rect::new(0.0,0.0,16.0,16.0);
    let mut reference = Gfx::new(Mono,64);
    reference.begin(Color::default());
    reference.add_image(1,2048,2048,source.clone());
    assert!(reference.image(1,rect));
    assert_eq!(reference.images[&1].rgba.len(),16_777_216);
    let mut g = Gfx::new(Mono,64);
    for _ in 0..2 {
        g.begin(Color::default());
        g.uploads.clear();
        assert!(g.streamed_full_image(1,[2048,2048],&source,rect));
        assert_eq!(g.images[&1].rgba.capacity(),0);
        assert_eq!(g.dl.instances,reference.dl.instances);
        assert_eq!(g.uploads.data,reference.uploads.data);
        g.reset_atlas();
    }
    let mut g = Gfx::new(Mono,16);
    g.begin(Color::default());
    assert!(g.streamed_background_image(Some((1,[15,15],&[8;900]))));
    assert_eq!(g.images[&BACKGROUND_IMAGE].rgba.capacity(),0);
    assert!(!g.streamed_full_image(1,[2048,2048],&source,rect));
    g.begin(Color::default());
    assert!(g.streamed_full_image(1,[2048,2048],&source,rect));
    assert!(g.streamed_background_image(None));
    assert!(!g.has_image(BACKGROUND_IMAGE));
}

#[test]
fn repeated_and_reversed_clusters_follow_their_cell_origins() {
    let origins = [(1,0.0),(3,10.0),(6,20.0),(10,30.0)];
    let mut end = 0;
    for cluster in [0,1,1,3,5,8,11,6,6,1,10,0] {
        end = cluster_end(&origins,end,cluster);
        assert_eq!(end,origins.partition_point(|&(byte,_)| byte <= cluster));
    }
    assert_eq!(cluster_end(&[],0,0),0);
}
