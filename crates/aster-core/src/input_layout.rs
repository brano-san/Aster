use crate::primary_selection::{Field, FieldLayout};
use aster_gfx::render::Rect;
use aster_gfx::text::{FontStyle, Gfx, ShapedText, TextBackend};
use std::ops::Range;
use std::sync::Arc;

#[derive(Default)]
pub(crate) struct Cache {
    last: Option<Layout>,
    used: bool,
}

struct Layout {
    field: Field,
    text: Arc<str>,
    style: FontStyle,
    atlas: u64,
    stops: Vec<(u32, f32)>,
}

pub(crate) struct Window {
    pub layout: FieldLayout,
    pub range: Range<usize>,
    pub x: f32,
    pub selection: Option<(f32, f32)>,
}

fn ordered(text: &str, shape: &ShapedText) -> Option<Vec<(u32, f32)>> {
    let mut stops = Vec::with_capacity(shape.glyphs.len() + 1);
    let mut last = (0, 0.0);
    for glyph in &shape.glyphs {
        if glyph.cluster < last.0 || glyph.x < last.1 || !text.is_char_boundary(glyph.cluster as usize) { return None; }
        last = (glyph.cluster, glyph.x);
        if stops.last().is_none_or(|&(at, _)| at != glyph.cluster) { stops.push(last); }
    }
    if shape.width < last.1 || stops.is_empty() { return None; }
    stops.push((text.len().try_into().ok()?, shape.width));
    Some(stops)
}

impl Layout {
    fn window(&self, bounds: Rect, positions: Option<(usize, usize)>) -> Window {
        let stops = &self.stops;
        let caret = |idx| stops[stops.partition_point(|p| (p.0 as usize) < idx).min(stops.len() - 1)].1;
        let selection = positions.map(|(a, b)| (caret(a), caret(b)));
        let offset = selection.map_or(0.0, |(_, x)| (x - bounds.w + 2.0).max(0.0));
        let origin = bounds.x - offset;
        let start = stops.partition_point(|p| p.1 < offset).saturating_sub(8);
        let end = (stops.partition_point(|p| p.1 < offset + bounds.w) + 8).min(stops.len() - 1);
        let range = stops[start].0 as usize..stops[end].0 as usize;
        let layout = FieldLayout {
            field: self.field,
            text: self.text.clone(),
            bounds,
            stops: stops[start..=end].iter().map(|&(i, x)| (i as usize, origin + x)).collect(),
        };
        Window { layout, range, x: origin + stops[start].1, selection: selection.map(|(a,b)| (origin+a, origin+b)) }
    }
}

impl Cache {
    pub(crate) fn begin_frame(&mut self) {
        if !self.used { self.last = None; }
        self.used = false;
    }

    pub(crate) fn window<B: TextBackend>(&mut self, g: &mut Gfx<B>, field: Field, bounds: Rect, text: &str, style: FontStyle, positions: Option<(usize, usize)>) -> Option<Window> {
        use crate::overlay::OverlayKind;
        if text.len() < 2048 || !matches!(field, Field::Search(_) | Field::Palette(OverlayKind::Commands | OverlayKind::Tabs | OverlayKind::Profiles | OverlayKind::Schemes | OverlayKind::Matches(_))) { return None; }
        let atlas = g.atlas_generation();
        if self.last.as_ref().is_none_or(|v| v.field != field || v.style != style || v.atlas != atlas || v.text.as_ref() != text) {
            let stops = ordered(text, g.shape(text, style))?;
            self.last = Some(Layout { field, text: text.into(), style, atlas, stops });
        }
        self.used = true;
        Some(self.last.as_ref()?.window(bounds, positions))
    }
}

#[cfg(test)]
#[path = "../test/input_layout.rs"]
mod tests;
