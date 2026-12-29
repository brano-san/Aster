use aster_gfx::render::Color;
use aster_vt::{luminance, Palette, Rgb};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    pub dark: bool,
    pub background: Color,
    pub foreground: Color,
    pub chrome: Color,
    pub tab_active: Color,
    pub tab_hover: Color,
    pub text: Color,
    pub text_dim: Color,
    pub text_dim_selected: Color,
    pub accent: Color,
    pub accent_selected: Color,
    pub on_accent: Color,
    pub divider: Color,
    pub button_hover: Color,
    pub button_press: Color,
    pub close_hover: Color,
    pub overlay: Color,
    pub overlay_border: Color,
    pub selection: Color,
    pub search_match: Rgb,
    pub search_current: Rgb,
    pub shadow: Color,
    pub dim: Color,
    pub surface: Color,
    pub error: Color,
    pub waiting: Color,
    pub done: Color,
}

pub(crate) const SELECTED_ROW: u8 = 0x38;
const STRONGEST_FILL: u8 = 0x52;
const TEXT_RATIO: f32 = 4.5;
const MARK_RATIO: f32 = 3.0;
const HINT_DIFFERENCE: f32 = 1.4;
const SELECTED_HINT_DIFFERENCE: f32 = 1.15;

pub fn color(c: Rgb) -> Color {
    Color::rgb((c.r as u32) << 16 | (c.g as u32) << 8 | c.b as u32)
}

pub(crate) fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round().clamp(0.0, 255.0) as u8;
    Rgb { r: f(a.r, b.r), g: f(a.g, b.g), b: f(a.b, b.b) }
}

fn contrast_ratio(a: Rgb, b: Rgb) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

pub(crate) fn see_through(bg: Rgb, alpha: u8) -> Rgb {
    let unknown = Rgb { r: 128, g: 128, b: 128 };
    mix(bg, unknown, f32::from(255 - alpha) / 255.0)
}

pub fn ensure_contrast(fg: Rgb, bg: Rgb, ratio: f32) -> Rgb {
    if ratio <= 1.0 || !ratio.is_finite() || contrast_ratio(fg, bg) >= ratio {
        return fg;
    }
    let black = Rgb { r: 0, g: 0, b: 0 };
    let white = Rgb { r: 255, g: 255, b: 255 };
    let target = if contrast_ratio(white, bg) > contrast_ratio(black, bg) { white } else { black };
    nearest(fg, target, |ink| contrast_ratio(ink, bg) >= ratio)
}

fn nearest(from: Rgb, to: Rgb, passes: impl Fn(Rgb) -> bool) -> Rgb {
    if passes(from) { return from; }
    let (mut lo, mut hi) = (0, 255);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if passes(mix(from, to, mid as f32 / 255.0)) {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    mix(from, to, hi as f32 / 255.0)
}

fn nearest_tint(from: Rgb, shade: Rgb, passes: impl Fn(Rgb) -> bool) -> Rgb {
    let peak = from.r.max(from.g).max(from.b);
    if luminance(shade) < 0.5 || peak == 0 { return nearest(from, shade, passes); }
    let scale = |x: u8| (f32::from(x) * 255.0 / f32::from(peak)).round() as u8;
    let vivid = Rgb { r: scale(from.r), g: scale(from.g), b: scale(from.b) };
    if passes(vivid) { nearest(from, vivid, passes) } else { nearest(vivid, shade, passes) }
}

pub(crate) fn badge_ink(tint: u32) -> Color {
    let fill = Rgb { r: (tint >> 16) as u8, g: (tint >> 8) as u8, b: tint as u8 };
    color(ensure_contrast(Rgb { r: 255, g: 255, b: 255 }, fill, TEXT_RATIO))
}

impl Theme {
    pub fn from_palette(p: &Palette) -> Theme {
        Self::build(p)
    }

    pub(crate) fn fixed(p: &Palette, dark: bool) -> Theme {
        let mut theme = Self::build(if dark { &Palette::DARK } else { &Palette::LIGHT });
        theme.background = color(p.background);
        theme.foreground = color(p.foreground);
        theme
    }

    pub fn hint(&self, selected: bool) -> Color {
        if selected { self.text_dim_selected } else { self.text_dim }
    }

    pub fn accent_ink(&self, selected: bool) -> Color {
        if selected { self.accent_selected } else { self.accent }
    }

    pub fn disabled(&self) -> Color {
        self.text_dim.alpha(0xA0)
    }

    fn build(p: &Palette) -> Theme {
        let bg = p.background;
        let fg = p.foreground;
        let black = Rgb { r: 0, g: 0, b: 0 };
        let white = Rgb { r: 255, g: 255, b: 255 };
        let dark = contrast_ratio(white, bg) > contrast_ratio(black, bg);
        let shade = if dark { white } else { black };
        let surface_color = |rgb| ensure_contrast(rgb, shade, 12.0);
        let surface = surface_color(bg);
        let chrome = surface_color(mix(surface, black, if dark { 0.35 } else { 0.07 }));
        let overlay = if dark { surface_color(mix(surface, white, 0.06)) } else { surface };
        let hover = surface_color(mix(chrome, shade, 0.07));
        let button_hover = if dark { 0x1A } else { 0x14 };
        let button_press = if dark { 0x2A } else { 0x22 };
        let surfaces = [surface, chrome, overlay, hover];
        let filled = |fill: Rgb, alpha: u8| surfaces.map(|surface| mix(surface, fill, f32::from(alpha) / 255.0));
        let readable = |ink, backgrounds: &[Rgb], ratio| backgrounds.iter().all(|&background| contrast_ratio(ink, background) >= ratio);
        let hovered = filled(shade, button_hover);
        let resting = [surfaces, hovered].concat();
        let accent = nearest_tint(p.ansi[4], shade, |ink| readable(ink, &resting, TEXT_RATIO));
        let selected = filled(accent, SELECTED_ROW);
        let accent_selected = nearest_tint(accent, shade, |ink| readable(ink, &selected, TEXT_RATIO));
        let text_dim = nearest(mix(fg, surface, 0.45), shade, |ink| readable(ink, &resting, TEXT_RATIO));
        let text_dim_selected = nearest(text_dim, shade, |ink| readable(ink, &selected, TEXT_RATIO));
        let filled_or_resting = [&resting[..], &filled(shade, button_press), &filled(accent, STRONGEST_FILL)].concat();
        let text = nearest(fg, shade, |ink| readable(ink, &filled_or_resting, TEXT_RATIO)
            && contrast_ratio(ink, text_dim) >= HINT_DIFFERENCE && contrast_ratio(ink, text_dim_selected) >= SELECTED_HINT_DIFFERENCE);
        let error = nearest_tint(if dark { Rgb { r: 0xFF, g: 0x94, b: 0x90 } } else { Rgb { r: 0xA5, g: 0x23, b: 0x20 } }, shade,
            |ink| readable(ink, &resting, TEXT_RATIO) && readable(ink, &selected, TEXT_RATIO));
        let mark = |ink| color(nearest_tint(ink, shade, |ink| readable(ink, &resting, MARK_RATIO)));
        Theme {
            dark,
            background: color(bg),
            foreground: color(fg),
            chrome: color(chrome),
            tab_active: color(surface),
            tab_hover: color(hover),
            text: color(text),
            text_dim: color(text_dim),
            text_dim_selected: color(text_dim_selected),
            accent: color(accent),
            accent_selected: color(accent_selected),
            on_accent: color(ensure_contrast(surface, accent, 4.5)),
            divider: color(mix(surface, shade, if dark { 0.14 } else { 0.18 })),
            button_hover: color(shade).alpha(button_hover),
            button_press: color(shade).alpha(button_press),
            close_hover: Color::rgb(0xC42B1C),
            overlay: color(overlay),
            overlay_border: color(mix(overlay, shade, 0.12)),
            selection: color(accent).alpha(0x40),
            search_match: if dark { Rgb { r: 0xE5, g: 0xC0, b: 0x7B } } else { Rgb { r: 0x92, g: 0x66, b: 0x28 } },
            search_current: if dark { Rgb { r: 0xF0, g: 0xA0, b: 0x30 } } else { Rgb { r: 0xA7, g: 0x48, b: 0x16 } },
            shadow: Color::rgba(0x0000_0000).alpha(if dark { 0x90 } else { 0x40 }),
            dim: color(bg).alpha(0x40),
            surface: color(surface),
            error: color(error),
            waiting: mark(Rgb { r: 0xE0, g: 0x82, b: 0x3D }),
            done: mark(Rgb { r: 0x43, g: 0xA3, b: 0x6B }),
        }
    }
}

#[cfg(test)]
#[path = "../test/theme.rs"]
mod tests;
