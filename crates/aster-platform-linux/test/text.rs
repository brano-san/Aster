use super::*;

#[test]
fn preferred_face_supplies_missing_cells_only_for_mono() {
    let mut text = LinuxText::new();
    let sans = text.load(fonts::SANS, 0, false).unwrap();
    let icons = text.icons;
    text.adopted = true;
    text.fallback.clear();
    text.ui = [icons; 2];
    text.mono = [icons; 2];
    text.preferred = Some([sans; 2]);
    assert!(!text.faces[icons as usize].covers('A'));
    let icon = (0xe000..=0xf8ff).filter_map(char::from_u32).find(|&c| text.faces[icons as usize].covers(c)).unwrap();
    let mut shaped = ShapedText::default();
    let mono = FontStyle::new(FontFamily::Mono, 16.0, false);
    text.shape(&format!("A{icon}"), mono, &mut shaped);
    assert_eq!(shaped.glyphs.iter().map(|g| g.font).collect::<Vec<_>>(), [sans, icons]);
    text.shape("A", FontStyle::new(FontFamily::Ui, 16.0, false), &mut shaped);
    assert_eq!(shaped.glyphs[0].font, icons);
}

#[test]
fn mono_shape_plans_distinguish_enabled_and_disabled_features() {
    let mut text = LinuxText::new();
    let sans = text.load(fonts::SANS, 0, false).unwrap();
    text.mono = [sans; 2];
    let mut style = FontStyle::new(FontFamily::Mono, 16.0, false);
    let mut shaped = ShapedText::default();
    for enabled in [false, true, false] {
        style.ligatures = enabled;
        text.shape("->", style, &mut shaped);
        assert!(!shaped.glyphs.is_empty());
    }
    assert_eq!(text.faces[sans as usize].plans.len(), 2);
}

#[test]
fn mono_features_and_axes_do_not_change_ui_faces() {
    let mut text = LinuxText::new();
    let sans = text.load(fonts::SANS, 0, false).unwrap();
    text.adopted = true;
    text.mono = [sans; 2];
    text.ui = [sans; 2];
    let plan = FontPlan { features: vec![(*b"zero", true)], variations: vec![(WGHT, 450.0)], ..Default::default() };
    text.set_terminal_plan(&plan);
    assert_eq!(text.features[0].len(), 3);
    let mut shaped = ShapedText::default();
    let mono = FontStyle::new(FontFamily::Mono, 16.0, false);
    text.shape("0", mono, &mut shaped);
    let face = shaped.glyphs[0].font;
    if text.faces[sans as usize].hr.axes().get_by_tag(Tag::new(&WGHT)).is_some() {
        assert_ne!(face, sans);
        assert!(text.faces[face as usize].vars.contains(&(u32::from_be_bytes(WGHT), 450.0)));
    }
    text.shape("0", FontStyle::new(FontFamily::Ui, 16.0, false), &mut shaped);
    assert_eq!(shaped.glyphs[0].font, sans);
    text.set_terminal_plan(&FontPlan::default());
    text.shape("0", mono, &mut shaped);
    assert_eq!(shaped.glyphs[0].font, sans);
}

#[test]
fn stale_ui_faces_are_discarded_even_when_the_name_returns() {
    let mut text = LinuxText::new();
    let original = text.ui;
    let faces = || Box::new([false, true].map(|bold| Face::open(fonts::ICONS, 0, bold, false, None, &[]).unwrap()));
    assert!(text.set_ui_family("First"));
    assert!(text.set_ui_family("Second"));
    assert!(text.set_ui_family("First"));
    assert_eq!(text.ui, original);
    assert!(text.ui_pending);
    assert!(!text.apply_ready(worker::Ready::Ui(1, Some(faces()))));
    assert!(!text.apply_ready(worker::Ready::Ui(2, None)));
    assert!(text.ui_pending);
    assert!(text.apply_ready(worker::Ready::Ui(3, Some(faces()))));
    assert!(!text.ui_pending);
    assert_eq!(text.ui[0], text.icons);
    assert!(text.set_ui_family(""));
    assert!(!text.apply_ready(worker::Ready::Ui(3, Some(faces()))));
    assert_eq!(text.ui, original);
}

#[test]
fn late_defaults_and_fallback_invalidate_missing_glyphs() {
    let mut text = LinuxText::new();
    text.chars.insert(('A', false), NONE);
    let faces = Box::new([false, true].map(|bold| Face::open(fonts::ICONS, 0, bold, false, None, &[]).unwrap()));
    assert!(text.apply_ready(worker::Ready::Defaults { ui: Some(faces), mono: None, fallback: Vec::new() }));
    assert_eq!(text.ui[0], text.icons);
    assert!(text.chars.is_empty());
    let face = Face::open(fonts::SANS, 0, false, false, None, &[]);
    assert!(text.apply_ready(worker::Ready::Fallback(0, 'A', vec![face], true)));
    assert_ne!(text.face_for(text.icons, None, 'A', false), text.icons);
}

#[test]
fn placed_burst_releases_storage() {
    let glyph = Placed { id: 1, cluster: 0, advance: 1., dx: 0., dy: 0. };
    let mut placed = Vec::new();
    for size in std::iter::once(1 << 20).chain(std::iter::repeat_n(80, 200)) {
        placed.clear();
        placed.resize(size, glyph);
        trim_shape(&mut placed);
    }
    let bytes = placed.capacity() * size_of::<Placed>();
    eprintln!("linux_placed_bytes={bytes}");
    assert!(placed.capacity() <= 65536);
}
