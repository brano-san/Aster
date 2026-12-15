#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
    pub fn inset(&self, dx: f32, dy: f32) -> Self {
        Self::new(self.x + dx, self.y + dy, (self.w - 2.0 * dx).max(0.0), (self.h - 2.0 * dy).max(0.0))
    }
    pub fn snap(&self) -> Self {
        let (x, y) = (self.x.round(), self.y.round());
        Self::new(x, y, (self.right().round() - x).max(0.0), (self.bottom().round() - y).max(0.0))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Color(pub u32);

impl Color {
    pub const fn rgb(hex: u32) -> Self {
        Self::rgba((hex << 8) | 0xFF)
    }
    pub const fn rgba(hex: u32) -> Self {
        let (r, g, b, a) = (hex >> 24, (hex >> 16) & 0xFF, (hex >> 8) & 0xFF, hex & 0xFF);
        Self(r | g << 8 | b << 16 | a << 24)
    }
    pub const fn alpha(self, a: u8) -> Self {
        Self((self.0 & 0x00FF_FFFF) | (a as u32) << 24)
    }
    pub fn to_f32(self) -> [f32; 4] {
        let c = self.0;
        [c & 0xFF, (c >> 8) & 0xFF, (c >> 16) & 0xFF, c >> 24].map(|v| v as f32 / 255.0)
    }
}

pub mod kind {
    pub const SOLID: u32 = 0;
    pub const GLYPH: u32 = 1;
    pub const IMAGE: u32 = 2;
    pub const SHADOW: u32 = 3;
    pub const UNDERCURL: u32 = 4;
    pub const TILED_IMAGE: u32 = 5;
    pub const TERMINAL_GLYPH: u32 = 6;
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Instance {
    pub rect: [f32; 4],
    pub uv: [f32; 4],
    pub clip: [f32; 4],
    pub color: u32,
    pub radius: f32,
    pub border: f32,
    pub kind: u32,
}

const NO_CLIP: [f32; 4] = [-1e9, -1e9, 1e9, 1e9];

pub(crate) fn trim_instances(instances: &mut Vec<Instance>, small_frames: &mut u8) {
    let target = instances.len().saturating_mul(2).max(16_384);
    if instances.capacity() >= target.saturating_mul(2) {
        *small_frames += 1;
        if *small_frames == 60 {
            instances.shrink_to(target);
            *small_frames = 0;
        }
    } else { *small_frames = 0; }
}

pub struct DrawList {
    small_frames: u8,
    pub full_damage: bool,
    pub terminals: Vec<std::ops::Range<usize>>,
    pub clear: Color,
    pub instances: Vec<Instance>,
    pub round: bool,
    clip: [f32; 4],
}

impl Default for DrawList {
    fn default() -> Self {
        Self { small_frames: 0, full_damage: false, terminals: Vec::new(), clear: Color::default(), instances: Vec::with_capacity(4096), round: true, clip: NO_CLIP }
    }
}

impl DrawList {
    pub fn reset(&mut self, clear: Color) {
        self.full_damage = false;
        self.terminals.clear();
        self.clear = clear;
        trim_instances(&mut self.instances,&mut self.small_frames);
        self.instances.clear();
        self.clip = NO_CLIP;
    }

    pub fn set_clip(&mut self, r: Option<Rect>) {
        self.clip = r.map_or(NO_CLIP, |r| [r.x, r.y, r.right(), r.bottom()]);
    }

    pub fn confine(&mut self, from: usize, r: Rect) {
        let [x0, y0, x1, y1] = [r.x, r.y, r.right(), r.bottom()];
        for i in self.instances.iter_mut().skip(from) {
            let c = i.clip;
            i.clip = [c[0].max(x0), c[1].max(y0), c[2].min(x1), c[3].min(y1)];
        }
    }

    fn push(&mut self, r: Rect, uv: [f32; 4], color: Color, radius: f32, border: f32, kind: u32) {
        self.instances.push(Instance {
            rect: [r.x, r.y, r.w, r.h],
            uv,
            clip: self.clip,
            color: color.0,
            radius,
            border,
            kind,
        });
    }

    pub fn rect(&mut self, r: Rect, color: Color) {
        self.push(r.snap(), [0.0; 4], color, 0.0, 0.0, kind::SOLID);
    }

    fn corner(&self, radius: f32) -> f32 {
        if self.round { radius } else { 0.0 }
    }

    pub fn round_rect(&mut self, r: Rect, color: Color, radius: f32) {
        self.push(r.snap(), [0.0; 4], color, self.corner(radius), 0.0, kind::SOLID);
    }

    pub fn outline(&mut self, r: Rect, color: Color, radius: f32, width: f32) {
        self.push(r.snap(), [0.0; 4], color, self.corner(radius), width, kind::SOLID);
    }

    pub fn shadow(&mut self, r: Rect, color: Color, radius: f32, blur: f32) {
        self.push(r.inset(-blur, -blur).snap(), [0.0; 4], color, self.corner(radius), blur, kind::SHADOW);
    }

    pub fn undercurl(&mut self, r: Rect, color: Color, thickness: f32) {
        self.push(r, [0.0; 4], color, thickness, 0.0, kind::UNDERCURL);
    }

    pub fn circle(&mut self, r: Rect, color: Color) {
        self.push(r, [0.0; 4], color, r.w.min(r.h) / 2.0, 0.0, kind::SOLID);
    }

    pub fn ring(&mut self, r: Rect, color: Color, width: f32) {
        self.push(r, [0.0; 4], color, r.w.min(r.h) / 2.0, width, kind::SOLID);
    }

    pub fn pop_in(&mut self, from: usize, t: f32, center: (f32, f32)) {
        self.grow(from, t, center, 0.96);
    }

    pub fn grow(&mut self, from: usize, t: f32, center: (f32, f32), start: f32) {
        self.grow_range(from..self.instances.len(), t, center, start);
    }

    pub fn grow_range(&mut self, range: std::ops::Range<usize>, t: f32, center: (f32, f32), start: f32) {
        let t = t.clamp(0.0, 1.0);
        if t >= 1.0 {
            return;
        }
        let k = start + (1.0 - start) * t;
        let scale = |v: f32, c: f32| c + (v - c) * k;
        for i in &mut self.instances[range] {
            let [x, y, w, h] = i.rect;
            i.rect = [scale(x, center.0), scale(y, center.1), w * k, h * k];
            if i.kind != kind::TERMINAL_GLYPH { i.radius *= k; }
            i.color = times_alpha(i.color, t);
        }
    }

    pub fn fade(&mut self, from: usize, k: f32) {
        self.fade_range(from.min(self.instances.len())..self.instances.len(), k);
    }

    pub fn fade_range(&mut self, range: std::ops::Range<usize>, k: f32) {
        let k = k.clamp(0.0, 1.0);
        if k >= 1.0 {
            return;
        }
        for i in &mut self.instances[range] {
            i.color = times_alpha(i.color, k);
        }
    }

    pub fn nudge(&mut self, from: usize, dx: f32, dy: f32) {
        for i in self.instances.iter_mut().skip(from) {
            i.rect[0] += dx;
            i.rect[1] += dy;
        }
    }

    pub fn fit_preview(&mut self, from: usize, (x, y): (f32, f32), scale: f32, bounds: Rect) {
        for instance in &mut self.instances[from..] {
            let [left, top, w, h] = instance.rect;
            instance.rect = [x + left * scale, y + top * scale, w * scale, h * scale];
            let [l, t, r, b] = instance.clip;
            instance.clip = [(x + l * scale).max(bounds.x), (y + t * scale).max(bounds.y),
                (x + r * scale).min(bounds.right()), (y + b * scale).min(bounds.bottom())];
            if instance.kind != kind::TERMINAL_GLYPH {
                instance.radius *= scale;
                instance.border *= scale;
            }
        }
    }

    pub fn refit(&mut self, from: usize, was: Rect, to: Rect) {
        let (left, top) = (to.x - was.x, to.y - was.y);
        let (right, bottom) = (to.right() - was.right(), to.bottom() - was.bottom());
        for i in self.instances.iter_mut().skip(from) {
            let [x, y, w, h] = i.rect;
            i.rect = [x + left, y + top, (w + right - left).max(0.0), (h + bottom - top).max(0.0)];
        }
    }

    pub fn shift(&mut self, from: usize, dx: f32, dy: f32) {
        self.shift_range(from..self.instances.len(), dx, dy);
    }

    pub fn shift_range(&mut self, range: std::ops::Range<usize>, dx: f32, dy: f32) {
        for i in &mut self.instances[range] {
            i.rect[0] += dx;
            i.rect[1] += dy;
            if i.clip != NO_CLIP {
                i.clip = [i.clip[0] + dx, i.clip[1] + dy, i.clip[2] + dx, i.clip[3] + dy];
            }
        }
    }

    pub fn beneath(&mut self, at: usize, draw: impl FnOnce(&mut Self)) {
        let before = self.instances.len();
        draw(self);
        let added = self.instances.len() - before;
        self.instances[at.min(before)..].rotate_right(added);
    }

    pub fn glyph(&mut self, r: Rect, uv: [f32; 4], color: Color) {
        self.push(r, uv, color, 0.0, 0.0, kind::GLYPH);
    }

    pub fn image(&mut self, r: Rect, uv: [f32; 4], alpha: u8) {
        self.push(r, uv, Color(0xFFFF_FFFF).alpha(alpha), 0.0, 0.0, kind::IMAGE);
    }

    pub fn tiled_image(&mut self, r: Rect, uv: [f32; 4], [w, h]: [f32; 2], alpha: u8) {
        self.push(r, uv, Color(0xFFFF_FFFF).alpha(alpha), w, h, kind::TILED_IMAGE);
    }

    pub fn check(&mut self, r: Rect, color: Color) {
        let points = CHECK_POINTS.map(|(fx, fy)| (r.x + r.w * fx, r.y + r.h * fy));
        self.polyline(&points, check_stroke(r), color);
    }

    pub fn chevron(&mut self, center: (f32, f32), size: f32, degrees: f32, stroke: f32, color: Color) {
        let (sin, cos) = degrees.to_radians().sin_cos();
        let points = CHEVRON_POINTS.map(|(fx, fy)| (center.0 + size * (fx * cos - fy * sin), center.1 + size * (fx * sin + fy * cos)));
        self.polyline(&points, stroke, color);
    }

    pub fn polyline(&mut self, points: &[(f32, f32)], stroke: f32, color: Color) {
        if !stroke.is_finite() || stroke <= 0.0 { return; }
        for (&from, &to) in points.iter().zip(points.iter().skip(1)) {
            if ![from.0, from.1, to.0, to.1].into_iter().all(f32::is_finite) { continue; }
            let steps = ((to.0 - from.0).hypot(to.1 - from.1) / (stroke * 0.5)).ceil().max(1.0) as usize;
            if steps > 65536 { continue; }
            for k in 0..=steps {
                let t = k as f32 / steps as f32;
                let (x, y) = (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
                self.push(Rect::new(x - stroke / 2.0, y - stroke / 2.0, stroke, stroke), [0.0; 4], color, stroke / 2.0, 0.0, kind::SOLID);
            }
        }
    }
}

fn times_alpha(color: u32, k: f32) -> u32 {
    let a = ((color >> 24) as f32 * k).round() as u32;
    (color & 0x00FF_FFFF) | a << 24
}

const CHECK_POINTS: [(f32, f32); 3] = [(0.24, 0.52), (0.42, 0.70), (0.77, 0.32)];
const CHEVRON_POINTS: [(f32, f32); 3] = [(-0.25, -0.5), (0.25, 0.0), (-0.25, 0.5)];

pub fn check_stroke(r: Rect) -> f32 {
    (r.w.min(r.h) * 0.16).max(1.75)
}

#[cfg(test)]
#[path = "../test/render.rs"]
mod tests;
