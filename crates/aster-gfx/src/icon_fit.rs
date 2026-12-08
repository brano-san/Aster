use crate::render::{Instance, Rect};

pub fn is_icon(c: char) -> bool {
    matches!(c as u32, 0xE000..=0xF8FF | 0xF0000..=0xFFFFD) && !crate::boxdraw::is_procedural(c)
}

fn fit(ink: Rect, cell: Rect, next_is_space: bool) -> (f32, f32, f32) {
    let width = if next_is_space { cell.w * 2.0 } else { cell.w };
    let scale = (width/ink.w).min(cell.h/ink.h).min(1.0);
    let x = cell.x + (width-ink.w*scale)*0.5;
    let y = cell.y + (cell.h-ink.h*scale)*0.5;
    (scale, x-ink.x*scale, y-ink.y*scale)
}

pub fn fit_glyphs(glyphs: &mut [Instance], cell: Rect, next_is_space: bool) {
    let Some(first) = glyphs.first() else { return };
    let [mut left, mut top, w, h] = first.rect;
    let (mut right, mut bottom) = (left+w, top+h);
    for glyph in &glyphs[1..] {
        let [x,y,w,h] = glyph.rect;
        left = left.min(x);
        top = top.min(y);
        right = right.max(x+w);
        bottom = bottom.max(y+h);
    }
    if right <= left || bottom <= top { return; }
    let (scale, dx, dy) = fit(Rect::new(left, top, right-left, bottom-top), cell, next_is_space);
    for glyph in glyphs {
        let [x,y,w,h] = glyph.rect;
        glyph.rect = [x*scale+dx, y*scale+dy, w*scale, h*scale];
    }
}

#[cfg(test)]
#[path = "../test/icon_fit.rs"]
mod tests;
