use crate::motion::{Tween, POP, RESIZE};
use crate::panes::{Axis, Layout, Node, PaneId, Splitter};
use crate::rect_motion::RectMotion;
use aster_gfx::render::Rect;
use std::collections::BTreeMap;
use std::time::Instant;

#[derive(Default)]
pub(crate) struct PaneMotion {
    scope: Option<(u64, Rect)>,
    target: Option<Box<TargetLayout>>,
    moving: bool,
    zoom: Option<PaneId>,
    headers: Vec<PaneId>,
    panes: BTreeMap<PaneId, RectMotion>,
    splitters: BTreeMap<Vec<bool>, RectMotion>,
}

fn contains(outer: Rect, inner: Rect) -> bool {
    outer.x <= inner.x && outer.right() >= inner.right() && outer.y <= inner.y && outer.bottom() >= inner.bottom()
}

fn leading(r: Rect, axis: Axis) -> f32 {
    match axis { Axis::Horizontal => r.x, Axis::Vertical => r.y }
}

fn trailing(r: Rect, axis: Axis) -> f32 {
    match axis { Axis::Horizontal => r.right(), Axis::Vertical => r.bottom() }
}

fn collapsed(r: Rect, axis: Axis, at: f32) -> Rect {
    match axis {
        Axis::Horizontal => Rect::new(at, r.y, 0.0, r.h),
        Axis::Vertical => Rect::new(r.x, at, r.w, 0.0),
    }
}

fn reveal(pane: Rect, zoomed: Rect) -> Rect {
    if pane.right() <= zoomed.x {
        collapsed(pane, Axis::Horizontal, pane.x)
    } else if pane.x >= zoomed.right() {
        collapsed(pane, Axis::Horizontal, pane.right())
    } else if pane.bottom() <= zoomed.y {
        collapsed(pane, Axis::Vertical, pane.y)
    } else {
        collapsed(pane, Axis::Vertical, pane.bottom())
    }
}

struct TargetLayout {
    root: Node,
    bounds: Rect,
    gap: f32,
    scale: f32,
    panes: usize,
}

impl PaneMotion {
    pub(crate) fn place(&mut self, root: &Node, bounds: Rect, gap: f32, scale: f32, layout: &mut Layout) -> bool {
        if let Some(previous) = &self.target {
            if layout.panes.len() >= previous.panes && previous.bounds == bounds && previous.scale == scale
                && previous.gap == gap && &previous.root == root {
                layout.panes.truncate(previous.panes);
                return false;
            }
        }
        root.layout_into(bounds, gap, scale, layout);
        self.target = Some(Box::new(TargetLayout { root: root.clone(), bounds, gap, scale, panes: layout.panes.len() }));
        true
    }

    pub(crate) fn update(&mut self, tab: Option<&crate::app::Tab>, bounds: Rect, scale: f32, layout: &mut Layout, animate: bool, now: Instant) -> bool {
        let Some(tab) = tab else {
            *layout = Layout::default();
            *self = Self::default();
            return false;
        };
        let zoom = tab.zoomed.map(Node::Leaf);
        let gap = scale.round().max(1.0);
        let changed = self.place(zoom.as_ref().unwrap_or(&tab.root), bounds, gap, scale, layout);
        if !changed && !self.moving && self.scope == Some((tab.key, bounds)) && self.zoom == tab.zoomed { return false; }
        self.moving = self.settle(Some(tab.key), bounds, layout, tab.zoomed, animate, now);
        self.moving
    }

    pub fn settle(&mut self, tab: Option<u64>, bounds: Rect, layout: &Layout, zoom: Option<PaneId>, animate: bool, now: Instant) -> bool {
        let scope = tab.map(|key| (key, bounds));
        let same_panes = self.panes.len() == layout.panes.len() && layout.panes.iter().all(|(id, _)| self.panes.contains_key(id));
        let same_geometry = same_panes && layout.panes.iter().all(|(id, rect)| self.panes[id].to == *rect);
        let animate = animate && scope.is_some() && self.scope == scope && (!same_panes || same_geometry || self.zoom != zoom || self.headers != layout.headers);
        let unzoom = self.zoom.filter(|_| zoom.is_none())
            .and_then(|id| layout.panes.iter().find(|(pane, _)| *pane == id).map(|(_, rect)| *rect));
        let sources: Vec<_> = if animate && !same_panes && unzoom.is_none() {
            layout.splitters.iter().filter_map(|splitter| self.split_source(layout, splitter, now).map(|source| (splitter, source))).collect()
        } else {
            Vec::new()
        };
        let mut moving = false;
        if !same_panes {
            let live: std::collections::BTreeSet<_> = layout.panes.iter().map(|&(id, _)| id).collect();
            self.panes.retain(|id, _| live.contains(id));
        }
        for &(id, rect) in &layout.panes {
            let tween = self.panes.entry(id).or_insert_with(|| {
                let from = if let Some(zoomed) = unzoom {
                    reveal(rect, zoomed)
                } else {
                    sources.iter().find(|(splitter, _)| contains(splitter.span, rect))
                        .map_or(rect, |(splitter, at)| collapsed(rect, splitter.axis, *at))
                };
                RectMotion::at(from)
            });
            moving |= tween.aim(rect, animate, now, RESIZE);
        }
        if self.splitters.len() != layout.splitters.len() || layout.splitters.iter().any(|sp| !self.splitters.contains_key(&sp.path)) {
            let live: std::collections::BTreeSet<_> = layout.splitters.iter().map(|splitter| splitter.path.as_slice()).collect();
            self.splitters.retain(|path, _| live.contains(path.as_slice()));
        }
        for splitter in &layout.splitters {
            let fresh = if let Some((_, at)) = sources.iter().find(|(sp, _)| sp.path == splitter.path) {
                Some(RectMotion::at(collapsed(splitter.rect, splitter.axis, *at)))
            } else if let Some(zoomed) = unzoom.filter(|zoomed| contains(splitter.span, *zoomed)) {
                let before = leading(zoomed, splitter.axis) < leading(splitter.rect, splitter.axis);
                let at = if before { trailing(splitter.span, splitter.axis) } else { leading(splitter.span, splitter.axis) };
                Some(RectMotion::at(collapsed(splitter.rect, splitter.axis, at)))
            } else {
                None
            };
            if fresh.is_some() || !self.splitters.contains_key(&splitter.path) {
                self.splitters.insert(splitter.path.clone(), fresh.unwrap_or_else(|| RectMotion::at(splitter.rect)));
            }
            if let Some(tween) = self.splitters.get_mut(&splitter.path) {
                moving |= tween.aim(splitter.rect, animate, now, RESIZE);
            }
        }
        self.scope = scope;
        self.headers.clone_from(&layout.headers);
        self.zoom = zoom;
        moving
    }

    fn split_source(&self, layout: &Layout, splitter: &Splitter, now: Instant) -> Option<f32> {
        let (id, old) = self.panes.iter().find(|(_, old)| old.to == splitter.span)?;
        let (_, remaining) = layout.panes.iter().find(|(pane, rect)| pane == id && contains(splitter.span, *rect))?;
        let axis = splitter.axis;
        let old = old.value(now, RESIZE);
        Some(if leading(*remaining, axis) < leading(splitter.rect, axis) { trailing(old, axis) } else { leading(old, axis) })
    }

    pub fn pane(&self, id: PaneId, now: Instant) -> Rect {
        self.panes[&id].value(now, RESIZE)
    }

    pub fn splitter(&self, path: &[bool], now: Instant) -> Rect {
        self.splitters[path].value(now, RESIZE)
    }
}

pub(crate) struct RearrangeMotion {
    labels: Tween,
    drop: Tween,
    target: Option<Rect>,
}

impl Default for RearrangeMotion {
    fn default() -> Self {
        Self { labels: Tween::at(0.0), drop: Tween::at(0.0), target: None }
    }
}

impl RearrangeMotion {
    pub fn settle(&mut self, labels: bool, target: Option<Rect>, animate: bool, now: Instant) -> (f32, f32, bool) {
        if target != self.target {
            self.drop = Tween::at(0.0);
            self.target = target;
        }
        let labels_moving = self.labels.aim(if labels { 1.0 } else { 0.0 }, animate && labels, now, POP);
        let drop_moving = self.drop.aim(if target.is_some() { 1.0 } else { 0.0 }, animate, now, POP);
        (self.labels.value(now, POP), self.drop.value(now, POP), labels_moving || drop_moving)
    }
}

#[cfg(test)]
#[path = "../test/pane_motion.rs"]
mod tests;
