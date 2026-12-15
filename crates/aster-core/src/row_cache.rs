use crate::app::Metrics;
use aster_gfx::render::{Instance, Rect};
use aster_vt::{Flags, Palette, Rgb, Size};

pub(crate) type Decoration = (f32,f32,f32,Flags,Rgb,Rgb);

#[derive(PartialEq)]
pub(crate) struct Style {
    pub(crate) metrics: Metrics,
    pub(crate) inner: Rect,
    pub(crate) clip: Rect,
    pub(crate) palette: Palette,
    pub(crate) overrides: [Option<Rgb>; 269],
    pub(crate) size: Size,
    pub(crate) offset: usize,
    pub(crate) ligatures: bool,
    pub(crate) fit_icons: bool,
    pub(crate) blend: aster_gfx::text_blend::TextBlend,
    pub(crate) contrast: f32,
    pub(crate) atlas: u64,
    pub(crate) search_colors: [Rgb;2],
}

#[derive(Default)]
pub(crate) struct Row {
    pub(crate) secrets: Vec<crate::secret_mask::CellSecret>,
    pub(crate) generation: u64,
    pub(crate) dirty: bool,
    pub(crate) selection: Option<(usize,usize)>,
    pub(crate) matches: Vec<aster_vt::VisibleMatch>,
    pub(crate) background: Vec<Instance>,
    pub(crate) text: Vec<Instance>,
    shelves: Option<([u16; 4], u8)>,
    pub(crate) decorations: Vec<Decoration>,
}

#[derive(Default)]
pub(crate) struct Cache {
    style: Option<Box<Style>>,
    pub(crate) rows: Vec<Row>,
}

impl Cache {
    pub(crate) fn prepare(&mut self, style: Style, enabled: bool) -> bool {
        if enabled && self.style.as_deref() == Some(&style) { return false; }
        if self.style.as_ref().is_some_and(|old| old.size.cols > style.size.cols.saturating_mul(2)) {
            self.rows.clear();
        }
        self.rows.resize_with(style.size.rows, Row::default);
        if !enabled {
            self.style = None;
        } else if let Some(previous) = &mut self.style {
            **previous = style;
        } else {
            self.style = Some(Box::new(style));
        }
        true
    }
}

pub(crate) fn full_redraw() -> bool {
    static FULL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FULL.get_or_init(|| std::env::var("ASTER_FULL_REDRAW").is_ok_and(|v| v == "1"))
}

pub(crate) struct Ranges<'a> {
    matches: &'a [aster_vt::VisibleMatch],
    secrets: &'a [crate::secret_mask::CellSecret],
}

impl Row {
    pub(crate) fn cache_text(&mut self, instances: &[Instance]) {
        use aster_gfx::render::kind;
        self.text.clear();
        self.text.extend_from_slice(instances);
        self.shelves = None;
        if instances.len() > u16::MAX as usize { return; }
        let mut indices = [0; 4];
        let mut used = 0;
        for (i, instance) in instances.iter().enumerate() {
            if !matches!(instance.kind, kind::GLYPH | kind::TERMINAL_GLYPH | kind::IMAGE | kind::TILED_IMAGE) { continue; }
            if indices[..used].iter().any(|&j| instances[j as usize].uv[1] == instance.uv[1]) { continue; }
            if used == indices.len() { return; }
            indices[used] = i as u16;
            used += 1;
        }
        self.shelves = Some((indices, used as u8));
    }

    pub(crate) fn retained_text(&self) -> impl Iterator<Item = &Instance> {
        let n = self.shelves.map_or(self.text.len(), |(_, count)| usize::from(count));
        (0..n).map(|i| &self.text[self.shelves.as_ref().map_or(i, |(indices, _)| indices[i] as usize)])
    }

    pub(crate) fn ranges(&self) -> Ranges<'_> {
        Ranges { matches: &self.matches, secrets: &self.secrets }
    }
}

impl Ranges<'_> {
    pub(crate) fn masked(&mut self, column: usize) -> bool {
        while self.secrets.first().is_some_and(|s| s.columns.end <= column) {
            self.secrets = &self.secrets[1..];
        }
        self.secrets.first().is_some_and(|s| s.columns.start <= column)
    }

    pub(crate) fn matched(&mut self, column: usize) -> Option<bool> {
        while self.matches.first().is_some_and(|m| m.end <= column) {
            self.matches = &self.matches[1..];
        }
        self.matches.first().filter(|m| m.start <= column).map(|m| m.current)
    }
}

#[cfg(test)]
#[path = "../test/row_cache.rs"]
mod tests;
