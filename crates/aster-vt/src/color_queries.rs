use crate::{Listener, Palette, Rgb, Terminal, VtEvent};
use alacritty_terminal::term::color::Colors;
use std::sync::atomic::Ordering;

#[derive(Default)]
pub(crate) struct QueryColors {
    pub palette: Palette,
    pub overrides: Colors,
    pub subscribed: bool,
}

impl QueryColors {
    pub fn get(&self, index: usize) -> Option<Rgb> {
        let fallback = match index {
            0..=255 => self.palette.indexed(index as u8),
            256 => self.palette.foreground,
            257 => self.palette.background,
            258 => self.palette.cursor,
            _ => return None,
        };
        Some(self.overrides[index].unwrap_or(fallback))
    }
}

impl Listener {
    pub(crate) fn report_scheme(&self) {
        if self.replaying.load(Ordering::Relaxed) { return; }
        let background = self.colors.read().unwrap().palette.background;
        let reply = if crate::luminance(background) < 0.4 { b"\x1b[?997;1n" } else { b"\x1b[?997;2n" };
        (self.sink)(VtEvent::Write(reply.to_vec()));
    }
}

impl Terminal {
    pub fn set_palette(&self, palette: Palette) {
        let mut colors = self.listener.colors.write().unwrap();
        if colors.palette == palette { return; }
        colors.palette = palette;
        let subscribed = colors.subscribed;
        drop(colors);
        if subscribed { self.listener.report_scheme(); }
    }
}
