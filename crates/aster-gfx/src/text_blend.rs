use crate::render::{kind, Color, Instance};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Blending { Classic, Linear, Corrected }

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct TextBlend {
    pub mode: Blending,
    pub thicken: bool,
}

impl TextBlend {
    pub fn apply(self, glyphs: &mut [Instance], background: Color) {
        let mode = match self.mode { Blending::Classic => 0, Blending::Linear => 1, Blending::Corrected => 2 };
        let flags = mode + u8::from(self.thicken)*4;
        if flags == 0 { return; }
        for glyph in glyphs.iter_mut().filter(|glyph| glyph.kind == kind::GLYPH) {
            glyph.kind = kind::TERMINAL_GLYPH;
            glyph.radius = (background.0 & 0x00ff_ffff) as f32;
            glyph.border = f32::from(flags);
        }
    }

    pub fn coverage(self, coverage: f32, foreground_luminance: f32, background_luminance: f32) -> f32 {
        let mut a = coverage.clamp(0.0, 1.0);
        if self.thicken { a += 0.18*a*(1.0-a); }
        match self.mode {
            Blending::Classic => a*1.5/(1.0+a*0.5),
            Blending::Corrected => a + 0.7*(background_luminance-foreground_luminance)*a*(1.0-a),
            Blending::Linear => a,
        }
    }
}

pub fn linear(value: f32) -> f32 {
    if value <= 0.04045 { value/12.92 } else { ((value+0.055)/1.055).powf(2.4) }
}

pub fn srgb(value: f32) -> f32 {
    if value <= 0.0031308 { 12.92*value } else { 1.055*value.powf(1.0/2.4)-0.055 }
}

#[cfg(test)]
#[path = "../test/text_blend.rs"]
mod tests;
