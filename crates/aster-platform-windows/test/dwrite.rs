use super::*;

#[test]
fn mixed_script_runs_reuse_the_resolved_faces_across_frames() {
    struct Count { text: DWriteText, calls: usize, faces: usize }
    impl TextBackend for Count {
        fn shape(&mut self, s: &str, style: FontStyle, out: &mut ShapedText) {
            self.calls += 1;
            self.text.shape(s,style,out);
            self.faces = out.glyphs.iter().map(|g| g.font).collect::<std::collections::HashSet<_>>().len();
        }
        fn metrics(&mut self, style: FontStyle) -> FontMetrics { self.text.metrics(style) }
        fn rasterize(&mut self, key: GlyphKey, out: &mut GlyphBitmap) -> bool { self.text.rasterize(key,out) }
    }
    use aster_gfx::{render::Color,text::Gfx};
    let mut text = DWriteText::new().unwrap();
    text.set_mono_font("Consolas",[400,700]);
    let mut gfx = Gfx::new(Count { text,calls: 0,faces: 0 },2048);
    let lines: Vec<_> = (0..60).map(|i| format!("{i:02} {}", "A界🙂木🎨".repeat(12))).collect();
    let style = FontStyle { ligatures: true,..FontStyle::new(FontFamily::Mono,16.0,false) };
    let origins: Vec<Vec<_>> = lines.iter().map(|s| s.char_indices().enumerate().map(|(i,(byte,_))| (byte,i as f32 * 12.0)).collect()).collect();
    let frame = |g: &mut Gfx<Count>| {
        g.begin(Color::rgb(0));
        for (row,line) in lines.iter().enumerate() { g.cell_run(line,&origins[row],row as f32*16.0+12.0,style,Color::rgb(0xffffff)); }
    };
    frame(&mut gfx);
    assert_eq!(gfx.text.calls,60);
    assert!(gfx.text.faces >= 2);
    let start = std::time::Instant::now();
    for _ in 0..5 { gfx.with_transient_text(frame); }
    let cold = start.elapsed();
    let calls = gfx.text.calls;
    let start = std::time::Instant::now();
    for _ in 0..5 { frame(&mut gfx); }
    let warm = start.elapsed();
    assert_eq!(gfx.text.calls,calls);
    assert_eq!(calls,360);
    eprintln!("60 mixed rows: cold {:.2} us/frame; warm {:.2} us/frame",cold.as_secs_f64()*200000.0,warm.as_secs_f64()*200000.0);
}

#[test]
fn terminal_font_weights_invalidate_existing_directwrite_formats() {
    let mut text = DWriteText::new().unwrap();
    let regular = FontStyle::new(FontFamily::Mono, 16.0, false);
    let bold = FontStyle::new(FontFamily::Mono, 16.0, true);
    let ui = FontStyle::new(FontFamily::Ui, 16.0, true);
    assert_eq!(unsafe { text.format(regular).unwrap().GetFontWeight() }, DWRITE_FONT_WEIGHT_NORMAL);
    assert!(text.set_mono_font("Consolas", [300, 800]));
    assert_eq!(unsafe { text.format(regular).unwrap().GetFontWeight() }, DWRITE_FONT_WEIGHT(300));
    assert_eq!(unsafe { text.format(bold).unwrap().GetFontWeight() }, DWRITE_FONT_WEIGHT(800));
    assert_eq!(unsafe { text.format(ui).unwrap().GetFontWeight() }, DWRITE_FONT_WEIGHT_SEMI_BOLD);
}

#[test]
fn ranges_override_primary_and_bold_uses_its_configured_family_and_stretch() {
    let mut text = DWriteText::new().unwrap();
    let plan = FontPlan { stretch: 3, styles: ["Arial".into(), String::new(), String::new()], ranges: vec![('A', 'B', "Times New Roman".into())], ..Default::default() };
    text.set_terminal_plan(&plan);
    text.set_mono_font("Consolas", [400, 700]);
    let regular = FontStyle::new(FontFamily::Mono, 16.0, false);
    let bold = FontStyle::new(FontFamily::Mono, 16.0, true);
    assert_eq!(family_for(&mut text, regular, "A"), "Times New Roman");
    assert_eq!(family_for(&mut text, regular, "C"), "Consolas");
    assert_eq!(family_for(&mut text, bold, "C"), "Arial");
    assert_eq!(unsafe { text.format(bold).unwrap().GetFontStretch() }, DWRITE_FONT_STRETCH_CONDENSED);
    assert!(font_faces("Consolas").unwrap().iter().any(|f| f.weight == 700));
}

#[test]
fn system_font_families_filter_proportional_faces() {
    let all = font_families(false).unwrap();
    let monospace = font_families(true).unwrap();
    assert!(all.iter().any(|name| name == "Arial"));
    assert!(monospace.iter().any(|name| name == "Consolas"));
    assert!(monospace.iter().all(|name| name != "Arial" && all.contains(name)));
}

fn family_for(text: &mut DWriteText, style: FontStyle, s: &str) -> String {
    let mut shaped = ShapedText::default();
    text.shape(s, style, &mut shaped);
    assert_ne!(shaped.glyphs[0].id, 0, "missing glyph for {s}");
    let face = &text.faces[shaped.glyphs[0].font as usize].raw;
    let font = unsafe { text.collection.GetFontFromFontFace(face).unwrap() };
    DWriteText::family_name(&unsafe { font.GetFontFamily().unwrap() }, w!("en-us")).unwrap()
}

#[test]
fn preferred_fallback_only_supplies_missing_mono_glyphs() {
    let mut text = DWriteText::new().unwrap();
    let style = FontStyle::new(FontFamily::Mono, 16.0, false);
    assert!(text.set_mono_family("Consolas"));
    let original = family_for(&mut text, style, "ש");
    let symbol_face = family_for(&mut text, style, "⚜");
    let preferred = if original == "Times New Roman" { "Arial" } else { "Times New Roman" };
    let ui = FontStyle::new(FontFamily::Ui, 16.0, false);
    let ui_face = family_for(&mut text, ui, "ש");
    assert!(text.set_fallback_family(preferred));
    assert_eq!(family_for(&mut text, style, "ש"), preferred);
    assert_eq!(family_for(&mut text, style, "Ж"), "Consolas");
    assert_eq!(family_for(&mut text, style, "⚜"), symbol_face);
    assert_eq!(family_for(&mut text, ui, "ש"), ui_face);
    assert!(text.set_fallback_family(""));
    assert_eq!(family_for(&mut text, style, "ש"), original);
}

#[test]
fn mono_ligatures_follow_style_and_expose_byte_clusters() {
    let mut text = DWriteText::new().unwrap();
    assert!(text.set_mono_family("Calibri"));
    let mut style = FontStyle::new(FontFamily::Mono, 18.0, false);
    let mut shaped = ShapedText::default();
    text.shape("éfi", style, &mut shaped);
    assert_eq!(shaped.glyphs.iter().map(|g| g.cluster).collect::<Vec<_>>(), [0, 2, 3]);
    style.ligatures = true;
    text.shape("éfi", style, &mut shaped);
    assert_eq!(shaped.glyphs.iter().map(|g| g.cluster).collect::<Vec<_>>(), [0, 2]);
    assert!(shaped.glyphs[1].cluster_x > shaped.glyphs[0].cluster_x);
}

#[test]
fn missing_symbol_font_glyph_uses_requested_fallback() {
    let mut text = DWriteText::new().unwrap();
    assert!(text.set_mono_family("Segoe MDL2 Assets"));
    assert!(text.set_fallback_family("Times New Roman"));
    let style = FontStyle::new(FontFamily::Mono, 16.0, false);
    assert_eq!(family_for(&mut text, style, "Ж"), "Times New Roman");
    assert_eq!(family_for(&mut text, style, "\u{e700}"), "Segoe MDL2 Assets");
    assert!(text.set_fallback_family("Calibri"));
    let mut shaped = ShapedText::default();
    text.shape("éfi", FontStyle { ligatures: true, ..style }, &mut shaped);
    assert_eq!(shaped.glyphs.iter().map(|g| g.cluster).collect::<Vec<_>>(), [0, 2]);
    assert!(text.set_fallback_family("Segoe MDL2 Assets"));
    assert_ne!(family_for(&mut text, style, "Ж"), "Segoe MDL2 Assets");
}

#[test]
fn missing_family_enumerates_the_renderer_default_faces() {
    let faces = font_faces("Aster Missing Font Fixture").unwrap();
    assert!(!faces.is_empty());
    assert_eq!(faces, font_faces("").unwrap());
}

#[test]
fn terminal_typography_updates_custom_tags_and_axis_coordinates() {
    let mut text = DWriteText::new().unwrap();
    let plan = FontPlan { features: vec![(*b"zero", true), (*b"calt", false)], variations: vec![(*b"wght", 450.0)], ..Default::default() };
    text.set_terminal_plan(&plan);
    assert_eq!(text.axes[0].axisTag, DWRITE_FONT_AXIS_TAG_WEIGHT);
    assert_eq!(text.axes[0].value, 450.0);
    for (index, typography) in text.typography.iter().enumerate() {
        unsafe {
            assert_eq!(typography.GetFontFeatureCount(), 3);
            assert_eq!(typography.GetFontFeature(0).unwrap().parameter, index as u32);
            assert_eq!(typography.GetFontFeature(1).unwrap().parameter, 0);
            assert_eq!(typography.GetFontFeature(2).unwrap().nameTag.0, u32::from_le_bytes(*b"zero"));
        }
    }
    let mut shaped = ShapedText::default();
    text.shape("000", FontStyle::new(FontFamily::Mono, 16.0, false), &mut shaped);
    assert!(!shaped.glyphs.is_empty());
    text.set_terminal_plan(&FontPlan::default());
    assert!(text.axes.is_empty());
    assert_eq!(unsafe { text.typography[0].GetFontFeatureCount() }, 2);
}

#[test]
fn glyph_bounds_refuse_overflow_and_excessive_allocations() {
    use windows::Win32::Foundation::RECT;
    let ink = RECT { left: -1, top: -12, right: 7, bottom: 1 };
    assert_eq!(glyph_extent(ink), Some((8, 13)));
    assert_eq!(glyph_extent(RECT { right: i32::MAX, ..ink }), None);
    assert_eq!(glyph_extent(RECT { top: i32::MIN, bottom: i32::MIN, ..ink }), None);
    assert_eq!(glyph_extent(RECT { bottom: 8192, ..ink }), None);
}

thread_local! {
    static GROWTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub fn grow(capacity: usize, needed: usize) {
    if needed > capacity { GROWTH.with(|n| n.set(n.get() + 1)); }
}

#[test]
fn glyph_runs_reuse_storage_and_keep_cluster_positions() {
    let mut text = DWriteText::new().unwrap();
    let mut shaped = ShapedText::default();
    let mut checksum = 0u64;
    GROWTH.set(0);
    for index in 0..10_000 {
        let style = FontStyle { ligatures: index % 2 == 0, ..FontStyle::new(FontFamily::Mono, 16.0, index % 3 == 0) };
        let label = format!("{index:04} fi إختبار אבג 界 🚀");
        text.shape(&label, style, &mut shaped);
        assert!(!shaped.glyphs.is_empty());
        for g in &shaped.glyphs {
            assert!(label.is_char_boundary(g.cluster as usize));
            for value in [u32::from(g.id), g.x.to_bits(), g.y.to_bits(), g.cluster, g.cluster_x.to_bits()] {
                checksum = checksum.wrapping_mul(31).wrapping_add(u64::from(value));
            }
        }
    }
    text.shape("", FontStyle::new(FontFamily::Mono, 16.0, false), &mut shaped);
    assert!(shaped.glyphs.is_empty());
    eprintln!("labels=10000 growth={} run_bytes={} checksum={checksum:x}", GROWTH.get(), size_of::<Run>());
    assert!(GROWTH.get() < 64);
    assert!(size_of::<Run>() <= 48);
    let mut runs = text.collector.runs.lock().unwrap_or_else(PoisonError::into_inner);
    runs.rows.reserve(4097);
    runs.glyphs.reserve(65537);
    runs.clear();
    assert_eq!((runs.rows.capacity(), runs.glyphs.capacity()), (0, 0));
}

#[test]
fn native_shape_burst() {
    let mut text = DWriteText::new().unwrap();
    let mut shaped = ShapedText::default();
    let style = FontStyle::new(FontFamily::Mono, 16.0, false);
    let long = "x".repeat(1 << 20);
    let small = "x".repeat(80);
    let mut retained = 0;
    for step in 0..2 {
        let start = std::time::Instant::now();
        text.shape(&long, style, &mut shaped);
        let elapsed = start.elapsed();
        let bytes = || text.wide.capacity() * size_of::<u16>() + text.byte_of.capacity() * size_of::<u32>();
        let idle = bytes();
        for _ in 0..200 { text.shape(&small, style, &mut shaped); }
        assert_eq!(shaped.glyphs.len(), 80);
        let warm = text.wide.capacity() * size_of::<u16>() + text.byte_of.capacity() * size_of::<u32>();
        eprintln!("native_shape={step} idle_bytes={idle} warm_bytes={warm} long_us={}", elapsed.as_micros());
        retained = retained.max(idle.max(warm));
    }
    assert!(retained <= 65536 * 6);
}

#[test]
fn missing_family_never_uses_an_unconfirmed_index() {
    let mut text = DWriteText::new().unwrap();
    assert!(text.configured_family("Aster Missing Font Fixture").is_none());
    assert!(text.configured_family("Aster\0Missing").is_none());
    text.mono_family = "Aster Missing Font Fixture".encode_utf16().chain([0]).collect();
    assert!(text.design_metrics(FontFamily::Mono, false, false).is_none());
}

#[test]
fn glyph_input_keeps_separate_cluster_length_and_missing_offsets() {
    let ids = [12u16, 13];
    let clusters = [1u16, 1, 0, 99];
    let run = DWRITE_GLYPH_RUN { glyphCount: 2, glyphIndices: ids.as_ptr(), ..Default::default() };
    let desc = DWRITE_GLYPH_RUN_DESCRIPTION { stringLength: 4, clusterMap: clusters.as_ptr(), ..Default::default() };
    let mut runs = Runs::default();
    let input = unsafe { GlyphInput::borrow(&run, &desc) }.unwrap();
    assert_eq!(runs.append(input), 0..2);
    assert_eq!((runs.glyphs[0].first, runs.glyphs[1].first), (2, 0));
    assert_eq!(runs.glyphs[1].id, 13);
    assert_eq!(runs.glyphs[1].offset, (0.0, 0.0));
    assert_eq!(runs.glyphs[1].advance, 0.0);
}

fn rasterized(text: &mut DWriteText, s: &str, px: f32) -> GlyphBitmap {
    let style = FontStyle::new(FontFamily::Mono, px, false);
    let mut shaped = ShapedText::default();
    text.shape(s, style, &mut shaped);
    let glyph = &shaped.glyphs[0];
    let mut bitmap = GlyphBitmap::default();
    assert!(text.rasterize(GlyphKey { font: glyph.font, id: glyph.id, size_q: style.size_q, subpx: 0 }, &mut bitmap), "{s}");
    bitmap
}

#[test]
fn color_font_glyphs_become_premultiplied_rgba_and_other_glyphs_stay_masks() {
    let mut text = DWriteText::new().unwrap();
    let style = FontStyle::new(FontFamily::Mono, 32.0, false);
    let family = Some(family_for(&mut text, style, "🎨")).filter(|name| name == "Segoe UI Emoji");
    if crate::prerequisite::prerequisite(family, "Segoe UI Emoji").is_none() { return; }
    for s in ["🎨", "❤\u{fe0f}"] {
        let bitmap = rasterized(&mut text, s, 32.0);
        assert!(bitmap.color, "{s}");
        assert_eq!(bitmap.data.len(), (bitmap.width * bitmap.height * 4) as usize);
        let pixels = bitmap.data.as_chunks::<4>().0;
        assert!(pixels.iter().all(|p| p[..3].iter().all(|c| *c <= p[3])), "{s} is not premultiplied");
        assert!(pixels.iter().any(|p| p[3] == 255) && pixels.iter().any(|p| p[3] == 0));
        assert!(pixels.iter().any(|p| p[0].abs_diff(p[2]) > 40), "{s} has no color");
    }
    let heart = rasterized(&mut text, "❤\u{fe0f}", 32.0);
    let center = heart.data.as_chunks::<4>().0[(heart.height / 2 * heart.width + heart.width / 2) as usize];
    assert!(center[0] > 180 && center[2] < 120, "the red channel comes first: {center:?}");
    for s in ["A", "Ж", "❤", "❤\u{fe0e}", "✔", "⚠"] {
        let bitmap = rasterized(&mut text, s, 32.0);
        assert!(!bitmap.color, "{s}");
        assert_eq!(bitmap.data.len(), (bitmap.width * bitmap.height) as usize);
    }
}

#[test]
fn only_emoji_presentation_clusters_use_color_layers() {
    for s in ["😀", "✅", "⚡a", "❤\u{fe0f}", "☝\u{1f3fb}", "1\u{fe0f}\u{20e3}", "🇩🇪"] { assert!(colored_cluster(s), "{s}"); }
    for s in ["", "a", "❤", "✔ ", "⚠😀", "⚡\u{fe0e}", "1"] { assert!(!colored_cluster(s), "{s}"); }
}

#[test]
fn layers_blend_into_premultiplied_pixels() {
    let mut pixel = [0; 4];
    blend(&mut pixel, [200, 100, 0, 255], 255);
    assert_eq!(pixel, [200, 100, 0, 255]);
    blend(&mut pixel, [0, 0, 255, 255], 51);
    assert_eq!(pixel, [160, 80, 51, 255]);
    let mut pixel = [0; 4];
    blend(&mut pixel, [255, 0, 0, 51], 255);
    assert_eq!(pixel, [51, 0, 0, 51]);
}
