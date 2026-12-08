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
        self.rows.clear();
        self.rows.resize_with(style.size.rows,Row::default);
        self.style = enabled.then(|| Box::new(style));
        true
    }
}

pub(crate) fn full_redraw() -> bool {
    static FULL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FULL.get_or_init(|| std::env::var("ASTER_FULL_REDRAW").is_ok_and(|v| v == "1"))
}
