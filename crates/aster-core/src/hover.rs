use crate::app::{HoverLink, Shared};
use crate::input::HitArea;
use crate::links::Link;
use crate::motion::Glow;
use crate::panes::PaneId;
use aster_gfx::render::Color;
use crate::visible_text::VisibleText;
use aster_vt::{FairMutex, Size, TermMode, Terminal};
use std::sync::Arc;
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TabHover {
    Tab(u64),
    Close(u64),
    Plus,
    More,
    Menu,
    Settings,
}

#[derive(Default)]
pub(crate) struct HoverState {
    pub tabs: Glow<TabHover>,
    pub window: Glow<HitArea>,
    pub menu: Glow<usize>,
    pub overlay: Glow<usize>,
    pub settings: Glow<usize>,
    pub profiles: Glow<usize>,
    pub files: Glow<usize>,
}

struct LinkKey {
    terminal: std::sync::Weak<FairMutex<Terminal>>,
    pane: PaneId,
    seq: u64,
    offset: usize,
    size: Size,
    local: bool,
}

#[derive(Default)]
pub(crate) struct LinkCache {
    key: Option<LinkKey>,
    line: VisibleText,
    links: Option<Vec<Link>>,
    explicit: Option<HoverLink>,
}

impl LinkCache {
    pub(crate) fn link(&mut self, pane: PaneId, source: &Shared, local: bool, line: usize, col: usize) -> Option<HoverLink> {
        {
            let t = source.lock();
            if t.mode().intersects(TermMode::MOUSE_MODE) || line >= t.size().rows || col >= t.size().cols {
                return None;
            }
            let (seq, offset, size) = (t.seq(), t.display_offset(), t.size());
            let fresh = self.key.as_ref().is_some_and(|key| {
                key.pane == pane && std::ptr::eq(key.terminal.as_ptr(), Arc::as_ptr(source)) && key.seq == seq && key.offset == offset && key.size == size && key.local == local
            });
            if !fresh {
                self.explicit = None;
                self.links = None;
                self.key = Some(LinkKey { terminal: Arc::downgrade(source), pane, seq, offset, size, local });
            }
            if let Some(link) = &self.explicit {
                if link.segments.iter().any(|&(row, start, end)| line == row && (start..end).contains(&col)) { return Some(link.clone()); }
            }
            if let Some(found) = t.hyperlink_at(line, col) {
                let link = HoverLink { pane, target: found.uri, segments: found.segments, explicit: true };
                self.explicit = Some(link.clone());
                return Some(link);
            }
            if self.links.is_none() || !self.line.contains(line) {
                self.line.containing(&t, line);
                self.links = None;
            }
        }
        let at = self.line.position(line, col)?;
        let links = self.links.get_or_insert_with(|| if local { crate::links::find_local_links(&self.line.text) } else { crate::links::find_links(&self.line.text) });
        let index = links.partition_point(|link| link.end <= at);
        let link = links.get(index).filter(|link| link.start <= at)?;
        Some(HoverLink { pane, segments: self.line.segments(link.start, link.end), target: link.target.clone(), explicit: false })
    }
}

pub(crate) fn opacity(ink: Color, alpha: f32) -> Option<Color> {
    let alpha = ((ink.0 >> 24) as f32 * alpha.clamp(0.0, 1.0)).round() as u8;
    (alpha > 0).then(|| ink.alpha(alpha))
}

pub(crate) fn fill<K: Copy + Eq>(glow: &Glow<K>, key: K, now: Instant, ink: Color) -> Option<Color> {
    opacity(ink, glow.alpha(key, now))
}

#[cfg(test)]
#[path = "../test/hover.rs"]
mod tests;
