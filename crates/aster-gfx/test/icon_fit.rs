use super::*;

#[test]
fn private_use_ranges_exclude_procedural_glyphs_and_noncharacters() {
    for c in [0xE000,0xF8FF,0xF0000,0xFFFFD] { assert!(is_icon(char::from_u32(c).unwrap())); }
    for c in [0xD7FF,0xE0B0,0xE0BF,0xE0D4,0xF900,0xEFFFF,0xFFFFE,0x10FFFF] {
        assert!(!is_icon(char::from_u32(c).unwrap()));
    }
}

#[test]
fn overhangs_fit_in_one_or_two_cells_with_a_shared_scale_and_center() {
    let cell = Rect::new(20.0,30.0,10.0,20.0);
    let glyph = Instance { rect: [-4.0,-2.0,40.0,24.0], ..Default::default() };
    for (space, expected) in [(false,[20.0,37.0,10.0,6.0]),(true,[20.0,34.0,20.0,12.0])] {
        let mut glyphs = [glyph];
        fit_glyphs(&mut glyphs,cell,space);
        assert_eq!(glyphs[0].rect,expected);
    }
    let mut pieces = [Instance { rect: [3.0,8.0,4.0,4.0], ..Default::default() },Instance { rect: [7.0,8.0,2.0,4.0], ..Default::default() }];
    fit_glyphs(&mut pieces,cell,false);
    assert_eq!(pieces.map(|g| g.rect),[[22.0,38.0,4.0,4.0],[26.0,38.0,2.0,4.0]]);
}
