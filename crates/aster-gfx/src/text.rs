use crate::atlas::{Atlas, Slot};
use crate::hash::{self, FxHashMap, FxHashSet};
use crate::render::{kind, Color, DrawList, Instance, Rect};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum FontFamily {
    Ui,
    Icons,
    Mono,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct FontStyle {
    pub family: FontFamily,
    pub size_q: u16,
    pub bold: bool,
    pub italic: bool,
    pub ligatures: bool,
}

impl FontStyle {
    pub fn new(family: FontFamily, px: f32, bold: bool) -> Self {
        Self { family, size_q: (px * 4.0).round() as u16, bold, italic: false, ligatures: false }
    }
    pub fn italic(self, italic: bool) -> Self {
        Self { italic, ..self }
    }
    pub fn px(&self) -> f32 {
        self.size_q as f32 / 4.0
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ShapedGlyph {
    pub font: u16,
    pub id: u16,
    pub x: f32,
    pub y: f32,
    pub cluster: u32,
    pub cluster_x: f32,
}

#[derive(Clone, Debug, Default)]
pub struct ShapedText {
    pub glyphs: Vec<ShapedGlyph>,
    pub width: f32,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct GlyphKey {
    pub font: u16,
    pub id: u16,
    pub size_q: u16,
    pub subpx: u8,
}

#[derive(Clone, Debug, Default)]
pub struct GlyphBitmap {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
    pub color: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FontMetrics {
    pub ascent: f32,
    pub descent: f32,
}

pub trait TextBackend {
    fn shape(&mut self, text: &str, style: FontStyle, out: &mut ShapedText);
    fn rasterize(&mut self, key: GlyphKey, out: &mut GlyphBitmap) -> bool;
    fn metrics(&mut self, style: FontStyle) -> FontMetrics;
    fn set_terminal_plan(&mut self, _plan: &crate::font_plan::FontPlan) {}
    fn set_ui_family(&mut self, name: &str) -> bool {
        name.is_empty()
    }
    fn families(&mut self) -> Vec<String> {
        Vec::new()
    }
    fn set_mono_family(&mut self, name: &str) -> bool {
        name.is_empty()
    }
    fn set_mono_font(&mut self, name: &str, _weights: [u16; 2]) -> bool {
        self.set_mono_family(name)
    }
    fn set_fallback_family(&mut self, name: &str) -> bool {
        name.is_empty()
    }
    fn set_font_waker(&mut self, _wake: std::sync::Arc<dyn Fn() + Send + Sync>) {}
    fn poll_font_change(&mut self) -> bool {
        false
    }
}

#[derive(Default)]
pub struct Uploads {
    pub rects: Vec<(Slot, usize)>,
    pub data: Vec<u8>,
    recent_large: u8,
}

impl Uploads {
    fn clear_area(&mut self, area: Option<Slot>) {
        let Some(area) = area else { return };
        self.rects.push((area, self.data.len()));
        self.data.resize(self.data.len() + area.w as usize * area.h as usize * 4, 0);
    }

    fn push_rgba(&mut self, slot: Slot, clear: Option<Slot>, rgba: &[u8]) {
        let Some(area) = clear.filter(|area| slot.w >= 512 && slot.x >= area.x && slot.y >= area.y
            && slot.x + slot.w <= area.x + area.w && slot.y + slot.h <= area.y + area.h) else {
            self.clear_area(clear);
            self.rects.push((slot, self.data.len()));
            self.data.extend_from_slice(rgba);
            return;
        };
        let offset = self.data.len();
        let stride = area.w as usize * 4;
        let size = area.h as usize * stride;
        self.rects.push((area, offset));
        self.data.reserve(size);
        let first = offset + (slot.y - area.y) as usize * stride + (slot.x - area.x) as usize * 4;
        for (row, pixels) in rgba.chunks_exact(slot.w as usize * 4).enumerate() {
            self.data.resize(first + row * stride, 0);
            self.data.extend_from_slice(pixels);
        }
        self.data.resize(offset + size, 0);
    }

    pub fn clear(&mut self) {
        const LARGE: usize = 16 * 1024 * 1024;
        const MAX_RESERVE: usize = 128 * 1024 * 1024;
        self.rects.clear();
        let large = self.data.len() > LARGE;
        let isolated = large && self.recent_large == 0;
        self.recent_large = if large { 3 } else { self.recent_large.saturating_sub(1) };
        self.data.clear();
        if self.data.capacity() > MAX_RESERVE || (isolated || self.recent_large == 0) && self.data.capacity() > LARGE {
            self.data = Vec::new();
        }
    }

    pub fn release_idle(&mut self) {
        if self.data.is_empty() {
            self.recent_large = 0;
            if self.data.capacity() > 16 * 1024 * 1024 { self.data = Vec::new(); }
        }
    }
}

#[derive(Clone, Copy)]
struct GlyphSlot {
    slot: Slot,
    last_used: u64,
    left: i32,
    top: i32,
    color: bool,
}

#[derive(Clone, Copy)]
struct CellGlyph {
    c: char,
    style: FontStyle,
    generation: u64,
    subpx: u8,
    offset: (f32, f32),
    glyph: GlyphSlot,
    uv: [f32; 4],
}

const CELL_SLOTS: usize = 1024;

fn cell_index(c: char, style: FontStyle) -> usize {
    let code = c as usize;
    let mixed = code.wrapping_add((code / CELL_SLOTS).wrapping_mul(157));
    mixed.wrapping_add(usize::from(style.size_q).wrapping_mul(97) + usize::from(style.bold) * 251 + usize::from(style.italic) * 509) & (CELL_SLOTS - 1)
}

fn valid_rgba(w: u32, h: u32, len: usize) -> bool {
    len != 0 && (w as usize).checked_mul(h as usize).and_then(|n| n.checked_mul(4)) == Some(len)
}

struct Image {
    w: u32,
    h: u32,
    rgba: Vec<u8>,
    slot: Option<Slot>,
}

impl Image {
    fn upload(&self, slot: Slot, clear: Option<Slot>, uploads: &mut Uploads, rgba: &[u8]) {
        if (self.w,self.h) == (slot.w,slot.h) {
            uploads.push_rgba(slot, clear, rgba);
            return;
        }
        uploads.clear_area(clear);
        uploads.rects.push((slot,uploads.data.len()));
        let sample = |i: u32, src: u32, dst: u32| ((u64::from(i)*u64::from(src) + u64::from(src/2))/u64::from(dst)) as usize;
        let columns: Vec<_> = (0..slot.w).map(|i| sample(i,self.w,slot.w)*4).collect();
        uploads.data.reserve(slot.w as usize * slot.h as usize * 4);
        for y in 0..slot.h {
            let start = sample(y,self.h,slot.h) * self.w as usize * 4;
            let row = &rgba[start..start+self.w as usize*4];
            for &x in &columns { uploads.data.extend_from_slice(&row[x..x+4]); }
        }
    }
}

#[derive(Default)]
struct Shapes {
    entries: FxHashMap<u64, (Box<str>, FontStyle, ShapedText)>,
    bytes: usize,
    transient: Option<ShapedText>,
}

impl Shapes {
    fn len(&self) -> usize { self.entries.len() }

    fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
        self.transient = None;
    }
}

const SHAPE_BYTES: usize = 32 * 1024 * 1024;
const MISS_LIMIT: usize = 16384;
const BLOCKED_LIMIT: usize = 256;

#[derive(Clone,Copy,Hash,PartialEq,Eq)]
enum Blocked {
    Glyph(GlyphKey),
    Image(u64, [u32;2]),
}

const ELLIPSIS: &str = "…";
const MAX_SHAPES: usize = 50_000;
const BACKGROUND_IMAGE: u64 = u64::MAX;
const APPLICATION_ICON: u64 = u64::MAX - 1;

pub struct Gfx<B: TextBackend> {
    pub text: B,
    pub dl: DrawList,
    pub uploads: Uploads,
    atlas: Atlas,
    shapes: Shapes,
    glyphs: FxHashMap<GlyphKey, Option<GlyphSlot>>,
    cells: Vec<Option<CellGlyph>>,
    images: FxHashMap<u64, Image>,
    background_revision: Option<u64>,
    metrics: FxHashMap<FontStyle, FontMetrics>,
    scratch: GlyphBitmap,
    blocked: FxHashSet<Blocked>,
    glyph_deferrals: u64,
    ui_family: String,
    ui_found: bool,
    plan: Option<std::sync::Arc<crate::font_plan::FontPlan>>,
    mono_family: String,
    mono_weights: Option<[u16; 2]>,
    fallback_family: String,
}

fn cluster_end(origins: &[(usize,f32)], mut end: usize, cluster: usize) -> usize {
    if end > 0 && origins[end-1].0 > cluster {
        return origins[..end].partition_point(|&(byte,_)| byte <= cluster);
    }
    while end < origins.len() && origins[end].0 <= cluster { end += 1; }
    end
}

impl<B: TextBackend> Gfx<B> {
    pub fn new(text: B, atlas_size: u32) -> Self {
        Self {
            text,
            dl: DrawList::default(),
            uploads: Uploads::default(),
            atlas: Atlas::new(atlas_size),
            shapes: Default::default(),
            glyphs: Default::default(),
            cells: Vec::new(),
            images: Default::default(),
            background_revision: None,
            metrics: Default::default(),
            scratch: GlyphBitmap::default(),
            blocked: Default::default(),
            glyph_deferrals: 0,
            ui_family: String::new(),
            ui_found: true,
            mono_family: String::new(),
            plan: None,
            mono_weights: None,
            fallback_family: String::new(),
        }
    }

    pub fn set_terminal_plan(&mut self, plan: &std::sync::Arc<crate::font_plan::FontPlan>) {
        if self.plan.as_ref().is_some_and(|old| std::sync::Arc::ptr_eq(old, plan)) { return; }
        self.atlas.invalidate_generation();
        self.glyphs.clear();
        self.text.set_terminal_plan(plan);
        self.plan = Some(plan.clone());
        self.mono_weights = None;
        self.blocked.clear();
        self.shapes.clear();
        self.metrics.clear();
    }

    pub fn set_mono_family(&mut self, name: &str) {
        self.set_mono_font(name, self.mono_weights.unwrap_or([400, 700]));
    }

    pub fn set_mono_font(&mut self, name: &str, weights: [u16; 2]) {
        let weights = weights.map(|weight| weight.clamp(1, 1000));
        if self.mono_family != name || self.mono_weights != Some(weights) {
            self.atlas.invalidate_generation();
            self.text.set_mono_font(name, weights);
            name.clone_into(&mut self.mono_family);
            self.mono_weights = Some(weights);
            self.blocked.clear();
            self.shapes.clear();
            self.metrics.clear();
        }
    }

    pub fn set_ui_family(&mut self, name: &str) -> bool {
        if self.ui_family != name {
            self.ui_found = self.text.set_ui_family(name);
            self.ui_family = name.to_owned();
            self.blocked.clear();
            self.shapes.clear();
            self.cells.clear();
            self.metrics.clear();
        }
        self.ui_found
    }

    pub fn set_fallback_family(&mut self, name: &str) {
        if self.fallback_family != name {
            self.atlas.invalidate_generation();
            self.text.set_fallback_family(name);
            name.clone_into(&mut self.fallback_family);
            self.blocked.clear();
            self.shapes.clear();
        }
        if self.text.poll_font_change() {
            self.atlas.invalidate_generation();
            self.blocked.clear();
            self.shapes.clear();
            self.metrics.clear();
        }
    }

    pub fn begin(&mut self, clear: Color) {
        self.dl.reset(clear);
        self.atlas.begin_frame();
        self.blocked.clear();
        self.images.retain(|_,img| !img.rgba.is_empty() || img.slot.is_some());
        self.shapes.transient = None;
    }

    pub fn atlas_generation(&self) -> u64 {
        self.atlas.generation()
    }

    pub fn glyph_deferrals(&self) -> u64 {
        self.glyph_deferrals
    }

    pub fn retain_instances<'a>(&mut self, instances: impl Iterator<Item = &'a Instance>) {
        let size = self.atlas.size() as f32;
        let mut last = None;
        for i in instances {
            if matches!(i.kind, kind::GLYPH | kind::TERMINAL_GLYPH | kind::IMAGE | kind::TILED_IMAGE) && last != Some(i.uv[1]) {
                last = Some(i.uv[1]);
                self.atlas.retain_row((i.uv[1] * size).floor() as u32);
            }
        }
    }

    pub fn with_transient_text(&mut self, draw: impl FnOnce(&mut Self)) {
        let cached = std::mem::take(&mut self.shapes);
        draw(self);
        self.shapes = cached;
    }

    pub fn reset_atlas(&mut self) {
        self.atlas.clear();
        self.blocked.clear();
        self.glyphs.clear();
        for image in self.images.values_mut() {
            image.slot = None;
        }
        self.uploads.clear();
    }

    fn split(&mut self) -> (&mut Shapes, GlyphCtx<'_, B>) {
        let Self { shapes, text, glyphs, images, atlas, uploads, dl, blocked, glyph_deferrals, scratch, .. } = self;
        (shapes, GlyphCtx { text, glyphs, images, atlas, uploads, dl, blocked, glyph_deferrals, scratch })
    }

    pub fn metrics(&mut self, style: FontStyle) -> FontMetrics {
        let text = &mut self.text;
        if self.metrics.len() >= 4096 && !self.metrics.contains_key(&style) { self.metrics.clear(); }
        *self.metrics.entry(style).or_insert_with(|| text.metrics(style))
    }

    pub fn shape(&mut self, s: &str, style: FontStyle) -> &ShapedText {
        shape(&mut self.shapes, &mut self.text, s, style)
    }

    pub fn measure(&mut self, s: &str, style: FontStyle) -> f32 {
        self.shape(s, style).width
    }

    pub fn caret_x(&mut self, s: &str, style: FontStyle, idx: usize) -> f32 {
        let t = self.shape(s, style);
        t.glyphs.iter().find(|g| g.cluster as usize >= idx).map_or(t.width, |g| g.x)
    }

    pub fn hit(&mut self, s: &str, style: FontStyle, x: f32) -> usize {
        let t = self.shape(s, style);
        let mut best = (s.len(), (t.width - x).abs());
        for g in &t.glyphs {
            let d = (g.x - x).abs();
            if d < best.1 {
                best = (g.cluster as usize, d);
            }
        }
        best.0
    }

    pub fn text(&mut self, x: f32, y: f32, s: &str, style: FontStyle, color: Color, max_w: f32) -> f32 {
        let (shapes, mut ctx) = self.split();
        let t = shape(shapes, ctx.text, s, style);
        if t.width <= max_w {
            for g in &t.glyphs {
                ctx.draw(x + g.x, y + g.y, g, style, color);
            }
            return t.width;
        }
        let ell_w = shape(shapes, ctx.text, ELLIPSIS, style).width;
        let avail = max_w - ell_w;
        let t = shape(shapes, ctx.text, s, style);
        let mut end = 0.0;
        for (i, g) in t.glyphs.iter().enumerate() {
            let next = t.glyphs.get(i + 1).map_or(t.width, |n| n.x);
            if next > avail {
                break;
            }
            ctx.draw(x + g.x, y + g.y, g, style, color);
            end = next;
        }
        if avail > 0.0 {
            for g in &shape(shapes, ctx.text, ELLIPSIS, style).glyphs {
                ctx.draw(x + end + g.x, y + g.y, g, style, color);
            }
        }
        end + ell_w
    }

    pub fn cell(&mut self, x: f32, baseline: f32, c: char, style: FontStyle, color: Color) {
        let index = cell_index(c, style);
        let (generation, frame) = (self.atlas.generation(), self.atlas.frame());
        if let Some(hit) = self.cells.get_mut(index).and_then(Option::as_mut).filter(|e| e.c == c && e.style == style && e.generation == generation) {
            let px = x + hit.offset.0;
            let ix = px.floor();
            if ((px - ix) * 4.0) as u8 & 3 == hit.subpx {
                if hit.glyph.last_used != frame {
                    self.atlas.touch(hit.glyph.slot);
                    hit.glyph.last_used = frame;
                }
                let gs = hit.glyph;
                let r = Rect::new(ix + gs.left as f32, (baseline + hit.offset.1).round() - gs.top as f32, gs.slot.w as f32, gs.slot.h as f32);
                if gs.color {
                    self.dl.image(r, hit.uv, (color.0 >> 24) as u8);
                } else {
                    self.dl.glyph(r, hit.uv, color);
                }
                return;
            }
        }
        let mut buf = [0u8; 4];
        let s = c.encode_utf8(&mut buf);
        let (shapes, mut ctx) = self.split();
        let t = shape(shapes, ctx.text, s, style);
        let mut drawn = None;
        for g in &t.glyphs {
            drawn = ctx.draw(x + g.x, baseline + g.y, g, style, color).map(|(subpx, glyph)| (subpx, glyph, (g.x, g.y)));
        }
        if let (1, Some((subpx, glyph, offset))) = (t.glyphs.len(), drawn) {
            if self.cells.is_empty() {
                self.cells.resize(CELL_SLOTS, None);
            }
            let uv = uv(glyph.slot, self.atlas.size());
            self.cells[index] = Some(CellGlyph { c, style, generation: self.atlas.generation(), subpx, offset, glyph, uv });
        }
    }

    pub fn cell_run(&mut self, s: &str, origins: &[(usize, f32)], baseline: f32, style: FontStyle, color: Color) {
        let (shapes, mut ctx) = self.split();
        let t = shape(shapes, ctx.text, s, style);
        let mut end = 0;
        for g in &t.glyphs {
            end = cluster_end(origins,end,g.cluster as usize);
            if let Some(&(_, x)) = origins[..end].last() {
                ctx.draw(x + (g.x - g.cluster_x), baseline + g.y, g, style, color);
            }
        }
    }

    pub fn cell_box(&mut self, x: f32, y: f32, c: char, w: u32, h: u32, color: Color) -> bool {
        if !crate::boxdraw::is_procedural(c) || w > u16::MAX as u32 || h > u8::MAX as u32 {
            return false;
        }
        let key = GlyphKey { font: u16::MAX, id: c as u16, size_q: w as u16, subpx: h as u8 };
        let (_, mut ctx) = self.split();
        let gs = ctx.glyph(key, |_, _, bm| {
            let Some(data) = crate::boxdraw::rasterize(c, w, h) else { return false };
            *bm = GlyphBitmap { width: w, height: h, data, ..Default::default() };
            true
        });
        if let Some(gs) = gs {
            let size = ctx.atlas.size();
            ctx.dl.glyph(Rect::new(x, y, w as f32, h as f32), uv(gs.slot, size), color);
        }
        true
    }

    pub fn remove_image(&mut self, key: u64) { self.images.remove(&key); }

    pub fn has_image(&self, key: u64) -> bool {
        self.images.contains_key(&key)
    }

    pub fn resident_slot(&self, key: u64) -> Option<Slot> {
        self.images.get(&key)?.slot
    }

    pub fn image_size(&self, key: u64) -> Option<(u32, u32)> {
        self.images.get(&key).map(|i| (i.w, i.h))
    }

    pub fn add_image(&mut self, key: u64, w: u32, h: u32, rgba: Vec<u8>) {
        if !valid_rgba(w,h,rgba.len()) { return; }
        self.images.insert(key, Image { w, h, rgba, slot: None });
    }

    pub fn streamed_image(&mut self, key: u64, size: [u32;2], rgba: &[u8], rect: Rect, crop: [f32;4]) {
        if !valid_rgba(size[0],size[1],rgba.len()) { return; }
        let slot = if let Some(slot) = self.resident_slot(key) {
            self.atlas.touch(slot);
            slot
        } else {
            let [w,h] = size;
            let blocked = Blocked::Image(key,size);
            if self.blocked.contains(&blocked) { return; }
            let Some((slot, clear)) = self.split().1.allocate(w,h) else {
                if self.blocked.len() < BLOCKED_LIMIT { self.blocked.insert(blocked); }
                return;
            };
            self.uploads.push_rgba(slot, clear, rgba);
            self.images.insert(key, Image { w,h,rgba: Vec::new(),slot: Some(slot) });
            slot
        };
        let [x,y,right,bottom] = uv(slot,self.atlas.size());
        let half = 0.5 / self.atlas.size() as f32;
        let (w,h) = (right-x-2.0*half,bottom-y-2.0*half);
        let (x,y) = (x+half,y+half);
        self.dl.image(rect,[x+w*crop[0], y+h*crop[1], x+w*crop[2], y+h*crop[3]],255);
    }

    pub fn image(&mut self, key: u64, r: Rect) -> bool {
        self.image_alpha(key, r, 255)
    }

    pub fn image_alpha(&mut self, key: u64, r: Rect, alpha: u8) -> bool {
        let Some(slot) = self.image_slot(key) else { return false };
        self.dl.image(r, uv(slot, self.atlas.size()), alpha);
        true
    }

    pub fn set_background_image(&mut self, image: Option<(u64, [u32; 2], &[u8])>) {
        let revision = image.map(|(revision, _, _)| revision);
        if self.background_revision == revision {
            return;
        }
        self.images.remove(&BACKGROUND_IMAGE);
        if let Some((_, [width, height], rgba)) = image {
            self.add_image(BACKGROUND_IMAGE, width, height, rgba.to_vec());
        }
        self.background_revision = revision;
    }

    pub fn prepare_background_image(&mut self) {
        self.image_slot(BACKGROUND_IMAGE);
    }

    pub fn draw_background_image(&mut self, r: Rect, tile: Option<[f32; 2]>, alpha: u8) {
        let Some(slot) = self.image_slot(BACKGROUND_IMAGE) else { return };
        self.dl.tiled_image(r, uv(slot, self.atlas.size()), tile.unwrap_or([r.w, r.h]), alpha);
    }

    pub fn streamed_full_image(&mut self, key: u64, size: [u32;2], rgba: &[u8], rect: Rect) -> bool {
        let Some(slot) = self.streamed_slot(key,size,rgba) else { return false };
        self.dl.image(rect,uv(slot,self.atlas.size()),255);
        true
    }

    pub fn streamed_background_image(&mut self, image: Option<(u64,[u32;2],&[u8])>) -> bool {
        let revision = image.map(|(revision,_,_)| revision);
        if self.background_revision != revision {
            self.images.remove(&BACKGROUND_IMAGE);
            self.background_revision = revision;
        }
        image.is_none_or(|(_,size,rgba)| self.streamed_slot(BACKGROUND_IMAGE,size,rgba).is_some())
    }

    fn streamed_slot(&mut self, key: u64, [w,h]: [u32;2], rgba: &[u8]) -> Option<Slot> {
        if !valid_rgba(w,h,rgba.len()) { return None; }
        if self.image_size(key) != Some((w,h)) {
            self.images.insert(key, Image { w,h,rgba: Vec::new(),slot: None });
        }
        self.image_slot_from(key,Some(rgba))
    }

    fn image_slot(&mut self, key: u64) -> Option<Slot> { self.image_slot_from(key,None) }

    fn image_slot_from(&mut self, key: u64, pixels: Option<&[u8]>) -> Option<Slot> {
        let img = self.images.get(&key)?;
        let resident = img.slot;
        let empty = pixels.is_none() && img.rgba.is_empty();
        let (w,h) = (img.w,img.h);
        let exact = key == APPLICATION_ICON;
        let target = if exact { Some((w,h)) } else { self.atlas.image_target(w,h) };
        if let Some(slot) = resident {
            if empty || Some((slot.w,slot.h)) == target {
                self.atlas.touch(slot);
                return Some(slot);
            }
        }
        if empty { return None; }
        let fit = if exact { target } else { self.atlas.fit_image(w,h) };
        let larger = fit.filter(|&(width,height)| resident.is_none_or(|s| width > s.w || height > s.h));
        let Some((slot, clear)) = larger.and_then(|(width,height)| self.split().1.allocate(width,height)) else {
            let slot = resident?;
            self.atlas.touch(slot);
            return Some(slot);
        };
        let img = self.images.get_mut(&key).expect("registered image");
        img.upload(slot,clear,&mut self.uploads,pixels.unwrap_or(&img.rgba));
        img.slot = Some(slot);
        Some(slot)
    }
}

fn key(s: &str, style: FontStyle) -> u64 {
    hash::hash(&(s, style))
}

fn shape<'a, B: TextBackend>(
    shapes: &'a mut Shapes,
    text: &mut B,
    s: &str,
    style: FontStyle,
) -> &'a ShapedText {
    let k = key(s, style);
    shapes.transient = None;
    if !shapes.entries.get(&k).is_some_and(|(key, font, _)| &**key == s && *font == style) {
        let mut run = ShapedText::default();
        text.shape(s, style, &mut run);
        let bytes = s.len() + run.glyphs.capacity() * std::mem::size_of::<ShapedGlyph>();
        if bytes > SHAPE_BYTES { return shapes.transient.insert(run); }
        if shapes.len() >= MAX_SHAPES || shapes.bytes + bytes > SHAPE_BYTES { shapes.clear(); }
        if let Some((old, _, run)) = shapes.entries.insert(k, (s.into(), style, run)) {
            shapes.bytes -= old.len() + run.glyphs.capacity() * std::mem::size_of::<ShapedGlyph>();
        }
        shapes.bytes += bytes;
    }
    &shapes.entries[&k].2
}

fn uv(s: Slot, size: u32) -> [f32; 4] {
    let n = size as f32;
    [s.x as f32 / n, s.y as f32 / n, (s.x + s.w) as f32 / n, (s.y + s.h) as f32 / n]
}

struct GlyphCtx<'a, B> {
    text: &'a mut B,
    glyphs: &'a mut FxHashMap<GlyphKey, Option<GlyphSlot>>,
    images: &'a mut FxHashMap<u64, Image>,
    atlas: &'a mut Atlas,
    uploads: &'a mut Uploads,
    dl: &'a mut DrawList,
    scratch: &'a mut GlyphBitmap,
    blocked: &'a mut FxHashSet<Blocked>,
    glyph_deferrals: &'a mut u64,
}

impl<B: TextBackend> GlyphCtx<'_, B> {
    fn draw(&mut self, px: f32, py: f32, g: &ShapedGlyph, style: FontStyle, color: Color) -> Option<(u8, GlyphSlot)> {
        let ix = px.floor();
        let subpx = ((px - ix) * 4.0) as u8 & 3;
        let key = GlyphKey { font: g.font, id: g.id, size_q: style.size_q, subpx };
        let gs = self.glyph(key, B::rasterize)?;
        let r = Rect::new(ix + gs.left as f32, py.round() - gs.top as f32, gs.slot.w as f32, gs.slot.h as f32);
        if gs.color {
            self.dl.image(r, uv(gs.slot, self.atlas.size()), (color.0 >> 24) as u8);
        } else {
            self.dl.glyph(r, uv(gs.slot, self.atlas.size()), color);
        }
        Some((subpx, gs))
    }

    fn allocate(&mut self, w: u32, h: u32) -> Option<(Slot, Option<Slot>)> {
        if let Some(slot) = self.atlas.alloc(w, h) {
            return Some((slot, None));
        }
        let area = self.atlas.evict(w, h)?;
        self.blocked.clear();
        let rows = area.y..area.y + area.h;
        self.glyphs.retain(|_, glyph| glyph.is_none_or(|g| !rows.contains(&g.slot.y)));
        for image in self.images.values_mut() {
            if image.slot.is_some_and(|s| rows.contains(&s.y)) {
                image.slot = None;
            }
        }
        let Some(slot) = self.atlas.alloc(w, h) else {
            self.uploads.clear_area(Some(area));
            return None;
        };
        Some((slot, Some(area)))
    }

    fn glyph(&mut self, key: GlyphKey, rasterize: impl FnOnce(&mut B, GlyphKey, &mut GlyphBitmap) -> bool) -> Option<GlyphSlot> {
        if let Some(cached) = self.glyphs.get_mut(&key) {
            let glyph = cached.as_mut()?;
            if glyph.last_used != self.atlas.frame() {
                self.atlas.touch(glyph.slot);
                glyph.last_used = self.atlas.frame();
            }
            return Some(*glyph);
        }
        let blocked = Blocked::Glyph(key);
        if self.blocked.contains(&blocked) {
            *self.glyph_deferrals = self.glyph_deferrals.wrapping_add(1);
            return None;
        }
        self.scratch.data.clear();
        self.scratch.color = false;
        if !rasterize(self.text, key, self.scratch) || self.scratch.width == 0 || self.scratch.height == 0 {
            if self.glyphs.len() < MISS_LIMIT { self.glyphs.insert(key, None); }
            return None;
        }
        let (w, h) = (self.scratch.width, self.scratch.height);
        let per_pixel = if self.scratch.color { 4 } else { 1 };
        let bytes = (w as usize).checked_mul(h as usize).and_then(|n| n.checked_mul(per_pixel));
        if bytes != Some(self.scratch.data.len()) || !self.atlas.can_fit(w, h) {
            if self.glyphs.len() < MISS_LIMIT { self.glyphs.insert(key, None); }
            return None;
        }
        let Some((slot, clear)) = self.allocate(w, h) else {
            *self.glyph_deferrals = self.glyph_deferrals.wrapping_add(1);
            if self.blocked.len() < BLOCKED_LIMIT { self.blocked.insert(blocked); }
            return None;
        };
        self.uploads.clear_area(clear);
        let bm = &*self.scratch;
        self.uploads.rects.push((slot, self.uploads.data.len()));
        if bm.color {
            self.uploads.data.extend_from_slice(&bm.data);
        } else {
            self.uploads.data.extend(bm.data.iter().flat_map(|&a| [a, a, a, a]));
        }
        let glyph = GlyphSlot { slot, last_used: self.atlas.frame(), left: bm.left, top: bm.top, color: bm.color };
        self.glyphs.insert(key, Some(glyph));
        Some(glyph)
    }
}

#[cfg(test)]
#[path = "../test/text.rs"]
mod tests;
