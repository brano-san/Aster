use crate::app::App;
use crate::config::Config;
use crate::input::{Event, Key, Mods};
use crate::profile::Profile;
use aster_gfx::text::{FontMetrics, FontStyle, GlyphBitmap, GlyphKey, ShapedGlyph, ShapedText, TextBackend};
use std::sync::Arc;

pub(crate) struct Mono;

impl TextBackend for Mono {
    fn shape(&mut self, text: &str, _: FontStyle, out: &mut ShapedText) {
        out.glyphs.clear();
        for (i, (b, c)) in text.char_indices().enumerate() {
            out.glyphs.push(ShapedGlyph { font: 0, id: c as u16, x: i as f32 * 8.0, y: 0.0, cluster: b as u32, cluster_x: i as f32 * 8.0 });
        }
        out.width = out.glyphs.len() as f32 * 8.0;
    }
    fn rasterize(&mut self, _: GlyphKey, out: &mut GlyphBitmap) -> bool {
        *out = GlyphBitmap { left: 0, top: 10, width: 6, height: 10, data: vec![255; 60], color: false };
        true
    }
    fn metrics(&mut self, _: FontStyle) -> FontMetrics {
        FontMetrics { ascent: 12.0, descent: 4.0 }
    }
}

pub(crate) fn with_tabs(profile: Profile, count: usize) -> App {
    let mut a = App::new(Config::default(), vec![profile], true, None, Arc::new(|| {}));
    a.set_viewport(1000, 700, 1.0);
    for _ in 0..count { a.open_default_tab(); }
    a
}

pub(crate) fn first_frame() -> (App, aster_gfx::text::Gfx<Mono>) {
    let mut a = with_tabs(Profile::new("local:a", "a", "shell.exe", &[]), 1);
    let mut g = aster_gfx::text::Gfx::new(Mono, 1024);
    a.frame(&mut g, false);
    (a, g)
}

pub(crate) fn ready(config: Config) -> App {
    let mut a = App::new(config, vec![Profile::new("local:a", "A", "a.exe", &[])], true, None, Arc::new(|| {}));
    a.set_viewport(1000, 700, 1.0);
    a.open_default_tab();
    a.chrome = a.tab_chrome();
    let pane = a.focused_pane().unwrap();
    a.panes.get_mut(&pane).unwrap().pending = None;
    a.take_effects();
    a
}

pub(crate) fn press(a: &mut App, key: Key, mods: Mods) {
    a.on_event(Event::Key { key, mods, pressed: true });
}

pub(crate) fn typed(a: &mut App, text: &str) {
    for c in text.chars() {
        a.on_event(Event::Char(c));
    }
}

pub(crate) fn settle(a: &mut App) {
    a.release_prompt();
}
