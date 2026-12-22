use super::*;

#[test]
fn ranges_follow_visible_columns_and_keep_exclusive_ends() {
    let mut row = Row::default();
    for (start, end) in [(0, 2), (2, 3), (4, 6), (7, 8)] {
        row.matches.push(aster_vt::VisibleMatch { line: 1, start, end, current: start == 2 });
        row.secrets.push(start..end);
    }
    let mut ranges = row.ranges();
    for column in [0, 2, 3, 5, 6, 8, 1024] {
        assert_eq!(ranges.masked(column), row.secrets.iter().any(|s| s.contains(&column)));
        assert_eq!(ranges.matched(column), row.matches.iter().find(|m| (m.start..m.end).contains(&column)).map(|m| m.current));
    }
    assert!(ranges.matches.is_empty());
    assert!(ranges.secrets.is_empty());
}

#[test]
fn retained_instances_cover_all_text_kinds_and_fall_back_on_overflow() {
    use aster_gfx::render::kind;
    let mut row = Row::default();
    let mut text = vec![Instance::default()];
    for (i, kind) in [kind::GLYPH, kind::IMAGE, kind::TERMINAL_GLYPH, kind::TILED_IMAGE].into_iter().enumerate() {
        let instance = Instance { kind, uv: [0.0, i as f32 * 0.1, 0.0, 0.0], ..Default::default() };
        text.extend([instance; 60]);
    }
    row.cache_text(&text);
    assert_eq!(row.retained_text().copied().collect::<Vec<_>>(), [text[1], text[61], text[121], text[181]]);
    text.push(Instance { kind: kind::GLYPH, uv: [0.0, 0.99, 0.0, 0.0], ..Default::default() });
    row.cache_text(&text);
    assert!(row.retained_text().eq(&text));
    row.cache_text(&vec![text[1]; 65536]);
    assert_eq!(row.retained_text().count(), 65536);
    row.cache_text(&text[60..62]);
    assert_eq!(row.retained_text().count(), 2);
    row.cache_text(&[]);
    assert_eq!(row.retained_text().count(), 0);
}

#[test]
fn continuous_decorations_merge_without_joining_dashes_or_color_changes() {
    let mut out = Vec::new();
    let fg = Palette::LIGHT.foreground;
    let other = Palette::LIGHT.background;
    let solid = Flags::UNDERLINE | Flags::STRIKEOUT;
    for col in 0..120 { decorate(&mut out, (col as f32 * 8.0, 0.0, 8.0, solid, fg, fg)); }
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].2, 960.0);
    decorate(&mut out, (960.0, 0.0, 16.0, solid, other, fg));
    assert_eq!(out.len(), 2);
    for style in [Flags::UNDERCURL, Flags::DOTTED_UNDERLINE, Flags::DASHED_UNDERLINE] {
        out.clear();
        decorate(&mut out, (0.0, 0.0, 16.0, style, fg, fg));
        decorate(&mut out, (16.0, 0.0, 8.0, style, fg, fg));
        assert_eq!(out.len(), 2);
    }
}

#[test]
fn glyphs_that_never_fit_the_atlas_do_not_request_more_frames() {
    let (mut a, _) = crate::support::first_frame();
    let mut g = aster_gfx::text::Gfx::new(crate::support::Mono, 24);
    let pane = a.focused_pane().unwrap();
    a.terminal(pane).unwrap().lock().feed("abcdefghijklmnopqrstuvwxyz\x1b[?25l".as_bytes());
    let mut now = a.clock() + std::time::Duration::from_secs(3600);
    for _ in 0..4 {
        a.frame_at(&mut g, false, now);
        now += std::time::Duration::from_secs(2);
    }
    assert!(a.panes[&pane].row_cache.rows.iter().any(|row| row.retry));
    assert!(!a.dirty && !a.motion);
    a.take_effects();
    a.frame_at(&mut g, false, now);
    assert!(!a.dirty && !a.take_effects().iter().any(|e| matches!(e, crate::app::Effect::Timer(_))));
}
