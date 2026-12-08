use super::*;

fn at(mask: &[u8], w: u32, x: u32, y: u32) -> u8 {
    mask[(y * w + x) as usize]
}

#[test]
fn light_lines_reach_every_edge_they_name_and_touch_no_other() {
    let (w, h) = (8, 16);
    let cross = rasterize('┼', w, h).unwrap();
    assert_eq!(at(&cross, w, 4, 0), 255);
    assert_eq!(at(&cross, w, 4, h - 1), 255);
    assert_eq!(at(&cross, w, 0, 8), 255);
    assert_eq!(at(&cross, w, w - 1, 8), 255);
    assert_eq!(at(&cross, w, 0, 0), 0);
    let corner = rasterize('┌', w, h).unwrap();
    assert_eq!(at(&corner, w, w - 1, 8), 255);
    assert_eq!(at(&corner, w, 4, h - 1), 255);
    assert_eq!(at(&corner, w, 0, 8), 0);
    assert_eq!(at(&corner, w, 4, 0), 0);
}

#[test]
fn heavy_lines_are_thicker_than_light_ones() {
    let (w, h) = (16, 32);
    let count = |c: char| rasterize(c, w, h).unwrap().iter().filter(|&&v| v == 255).count();
    assert!(count('━') > count('─'));
    assert_eq!(count('─'), (w * 2) as usize);
}

#[test]
fn blocks_shades_and_quadrants() {
    let (w, h) = (8, 16);
    assert!(rasterize('█', w, h).unwrap().iter().all(|&v| v == 255));
    let lower = rasterize('▄', w, h).unwrap();
    assert_eq!((at(&lower, w, 0, 0), at(&lower, w, 0, 15)), (0, 255));
    assert!(rasterize('▒', w, h).unwrap().iter().all(|&v| v == 128));
    let q = rasterize('▚', w, h).unwrap();
    assert_eq!((at(&q, w, 0, 0), at(&q, w, 7, 0), at(&q, w, 7, 15)), (255, 0, 255));
}

#[test]
fn powerline_triangle_points_right() {
    let (w, h) = (10, 20);
    let t = rasterize('\u{E0B0}', w, h).unwrap();
    assert_eq!(at(&t, w, 0, 10), 255);
    assert!(at(&t, w, 9, 10) > 0);
    assert_eq!(at(&t, w, 9, 0), 0);
}

#[test]
fn double_lines_and_other_chars_fall_back_to_the_font() {
    assert!(!is_procedural('═'));
    assert!(rasterize('╔', 8, 16).is_none());
    assert!(rasterize('a', 8, 16).is_none());
    assert!(is_procedural('╭') && is_procedural('╱') && is_procedural('░'));
    assert!(rasterize('╭', 8, 16).unwrap().iter().any(|&v| v > 0));
}

#[test]
fn coverage_and_atlas_ids_are_unambiguous_for_every_procedural_family() {
    let mut ids = std::collections::BTreeSet::new();
    for (first,last) in [(0x2500,0x259F),(0x25A0,0x25FF),(0x2800,0x28FF),(0xE0B0,0xE0D4),(0x1FB00,0x1FBAF),(0x1CD00,0x1CDE5)] {
        for code in first..=last {
            let c = char::from_u32(code).unwrap();
            let expected = match code {
                0x2500..=0x257F => !LINES[(code-0x2500) as usize].contains('3'),
                0x25A0..=0x25FF => matches!(code, 0x25A0..=0x25A2 | 0x25AA..=0x25AB | 0x25B2..=0x25C5 |
                    0x25CB | 0x25CF | 0x25E2..=0x25E6 | 0x25EF | 0x25F8..=0x25FF),
                0xE0C0..=0xE0D4 => matches!(code,0xE0D2 | 0xE0D4),
                0x1FB93 => false,
                _ => true,
            };
            assert_eq!(is_procedural(c), expected, "U+{code:04X}");
            if expected {
                assert!(ids.insert(code as u16));
                let mask = rasterize(c, 9, 17).unwrap();
                assert_eq!(mask.iter().any(|&v| v != 0), code != 0x2800, "U+{code:04X}");
            }
        }
    }
}

#[test]
fn mosaics_cover_shared_grid_edges_and_dots_use_braille_order() {
    for (w,h) in [(12,24),(17,31)] {
        let sextant = rasterize('\u{1FB00}',w,h).unwrap();
        let area = sextant.iter().filter(|&&a| a == 255).count() as f32 / (w*h) as f32;
        assert!((area-1.0/6.0).abs() < 0.02);
        for (c,bits,rows) in [('\u{1FB00}',1,3),('\u{1FB3B}',62,3),('\u{1CD00}',4,4),('\u{1CDE5}',254,4)] {
            let mask = rasterize(c,w,h).unwrap();
            for i in 0..rows*2 {
                let (x,y) = ((2*(i%2)+1)*w/4, (2*(i/2)+1)*h/(2*rows));
                assert_eq!(at(&mask,w,x,y), if bits & (1<<i) != 0 {255} else {0});
            }
        }
        let dots = rasterize('\u{2848}',w,h).unwrap();
        assert!(at(&dots,w,w/4,7*h/8) > 160 && at(&dots,w,3*w/4,h/8) > 160);
        assert_eq!(at(&dots,w,w/4,h/8),0);
    }
}

#[test]
fn separators_mirror_and_complementary_wedges_share_the_same_edge() {
    for (w,h) in [(8,16),(15,29)] {
        let right = rasterize('\u{E0B4}', w, h).unwrap();
        let left = rasterize('\u{E0B6}', w, h).unwrap();
        for y in 0..h { for x in 0..w { assert_eq!(at(&left,w,x,y),at(&right,w,w-1-x,y)); } }
        for i in 0..22 {
            let a = rasterize(char::from_u32(0x1FB3C+i).unwrap(),w,h).unwrap();
            let b = rasterize(char::from_u32(0x1FB52+i).unwrap(),w,h).unwrap();
            assert!(a.iter().zip(b).all(|(&x,y)| (i32::from(x)+i32::from(y)-255).abs() <= 1));
        }
    }
}
