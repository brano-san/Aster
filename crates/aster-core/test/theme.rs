use super::*;

fn gray(value: u8) -> Rgb {
    Rgb { r: value, g: value, b: value }
}

#[test]
fn default_dark_bright_black_is_readable_but_quieter_than_regular_text() {
    let palette = Palette::DARK;
    let gray = palette.indexed(8);
    assert!(contrast_ratio(gray, palette.background) >= 7.0);
    assert!(luminance(gray) < luminance(palette.foreground));
}

#[test]
fn see_through_backgrounds_move_towards_neutral_gray() {
    assert_eq!(see_through(gray(23), 255), gray(23));
    assert_eq!(see_through(gray(23), 0), gray(128));
    let faded = see_through(gray(23), 204);
    let ink = ensure_contrast(gray(0x31), faded, 4.5);
    assert!(contrast_ratio(ink, faded) >= 4.5);
    assert!(luminance(ink) > luminance(ensure_contrast(gray(0x31), gray(23), 4.5)));
}

#[test]
fn wcag_reference_colors() {
    assert!((contrast_ratio(gray(0), gray(255)) - 21.0).abs() < 0.001);
    assert!((luminance(Rgb { r: 255, g: 0, b: 0 }) - 0.2126).abs() < 0.0001);
    assert!((contrast_ratio(gray(119), gray(255)) - 4.478).abs() < 0.001);
}

#[test]
fn preserves_foreground_when_off_or_already_legible() {
    assert_eq!(ensure_contrast(gray(32), gray(32), 1.0), gray(32));
    assert_eq!(ensure_contrast(gray(221), gray(0), 7.0), gray(221));
}

#[test]
fn adjusts_to_nearest_passing_shade_in_both_directions() {
    for (bg, step) in [(gray(30), -1i16), (gray(230), 1)] {
        let fg = ensure_contrast(bg, bg, 7.0);
        assert!(contrast_ratio(fg, bg) >= 7.0);
        assert!(contrast_ratio(gray((i16::from(fg.r) + step) as u8), bg) < 7.0);
    }
}

#[test]
fn unreachable_contrast_uses_the_better_endpoint() {
    assert_eq!(ensure_contrast(gray(126), gray(128), 21.0), gray(0));
    assert_eq!(ensure_contrast(gray(66), gray(64), 21.0), gray(255));
}

fn unpack(color: Color) -> Rgb {
    let [r, g, b, _] = color.0.to_le_bytes();
    Rgb { r, g, b }
}

#[test]
fn derived_ui_ink_meets_minimum_contrast_on_light_dark_and_selected_surfaces() {
    for level in [28, 110, 128, 230] {
        let mut palette = Palette::DARK;
        palette.background = gray(level);
        palette.foreground = gray(level.saturating_add(2));
        palette.ansi[4] = gray(level.saturating_sub(2));
        let theme = Theme::from_palette(&palette);
        assert_eq!(theme.background, color(palette.background));
        assert!(contrast_ratio(unpack(theme.on_accent), unpack(theme.accent)) >= 4.5);
        for surface in [theme.surface, theme.chrome, theme.overlay, theme.tab_hover] {
            let background = unpack(surface);
            let selected = mix(background, unpack(theme.accent), f32::from(SELECTED_ROW) / 255.0);
            for ink in [theme.text, theme.text_dim, theme.accent] {
                assert!(contrast_ratio(unpack(ink), background) >= 4.5, "{level}: {ink:?} on {surface:?}");
            }
            for ink in [theme.text, theme.hint(true), theme.accent_ink(true)] {
                assert!(contrast_ratio(unpack(ink), selected) >= 4.5, "{level}: {ink:?} on selected {surface:?}");
            }
        }
    }
}

#[test]
fn fixed_ui_palette_preserves_the_terminal_colors() {
    let mut palette = Palette::DARK;
    palette.background = gray(85);
    palette.foreground = gray(160);
    let fixed = Theme::fixed(&palette, false);
    assert_eq!(fixed.background, color(palette.background));
    assert_eq!(fixed.foreground, color(palette.foreground));
    assert_eq!(fixed.surface, color(Palette::LIGHT.background));
    assert!(contrast_ratio(unpack(fixed.accent), unpack(fixed.surface)) >= 4.5);
    assert!(!fixed.dark);
}

fn over(background: Rgb, fill: Color) -> Rgb {
    mix(background, unpack(fill), (fill.0 >> 24) as f32 / 255.0)
}

fn colourfulness(c: Rgb) -> u8 {
    c.r.max(c.g).max(c.b) - c.r.min(c.g).min(c.b)
}

#[test]
fn every_built_in_scheme_keeps_its_ink_readable_and_hints_quieter_than_text() {
    let mut themes: Vec<_> = aster_vt::schemes::builtin().into_iter().map(|scheme| (scheme.name.clone(), scheme.palette, Theme::from_palette(&scheme.palette))).collect();
    for dark in [true, false] {
        let palette = if dark { Palette::DARK } else { Palette::LIGHT };
        themes.push((format!("fixed, dark {dark}"), palette, Theme::fixed(&palette, dark)));
    }
    assert!(themes.len() > 150);
    for (name, palette, theme) in themes {
        assert_eq!((theme.background, theme.foreground), (color(palette.background), color(palette.foreground)), "{name}");
        let check = |what: &str, ink: Color, background: Rgb, least: f32| {
            let ratio = contrast_ratio(unpack(ink), background);
            assert!(ratio >= least, "{name}: {what} has {ratio:.2} of {least}");
        };
        for surface in [theme.surface, theme.chrome, theme.overlay, theme.tab_hover].map(unpack) {
            for background in [surface, over(surface, theme.button_hover)] {
                for (what, ink) in [("text", theme.text), ("hint", theme.hint(false)), ("accent", theme.accent_ink(false)), ("error", theme.error)] {
                    check(what, ink, background, 4.5);
                }
                check("waiting", theme.waiting, background, 3.0);
                check("done", theme.done, background, 3.0);
            }
            let selected = over(surface, theme.accent.alpha(SELECTED_ROW));
            for (what, ink) in [("text", theme.text), ("hint", theme.hint(true)), ("accent", theme.accent_ink(true)), ("error", theme.error)] {
                check(what, ink, selected, 4.5);
            }
            check("pressed text", theme.text, over(surface, theme.button_press), 4.5);
            check("text on a strong fill", theme.text, over(surface, theme.accent.alpha(STRONGEST_FILL)), 4.5);
        }
        check("text on accent", theme.on_accent, unpack(theme.accent), 4.5);
        let difference = |selected| contrast_ratio(unpack(theme.text), unpack(theme.hint(selected)));
        assert!(difference(false) >= 1.35, "{name}: a hint looks like text, {:.2}", difference(false));
        assert!(difference(true) >= 1.1, "{name}: a hint on a selected row looks like text, {:.2}", difference(true));
        let (source, accent) = (palette.ansi[4], unpack(theme.accent));
        if colourfulness(source) >= 96 {
            assert!(colourfulness(accent) >= 32, "{name}: the accent {accent:?} lost the colour of {source:?}");
        }
    }
}

#[test]
fn badge_ink_stays_readable_on_any_tint() {
    for tint in [0x000000, 0xFFFFFF, 0xE0823D, 0x43A36B, 0x5DA9F6, 0x808080, 0xF2D64B] {
        let fill = Rgb { r: (tint >> 16) as u8, g: (tint >> 8) as u8, b: tint as u8 };
        assert!(contrast_ratio(unpack(badge_ink(tint)), fill) >= 4.5, "{tint:06x}");
    }
}
