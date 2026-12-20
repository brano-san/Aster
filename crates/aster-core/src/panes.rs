use aster_gfx::render::Rect;

pub type PaneId = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

impl Side {
    fn axis(self) -> Axis {
        match self {
            Side::Left | Side::Right => Axis::Horizontal,
            Side::Top | Side::Bottom => Axis::Vertical,
        }
    }

    fn before(self) -> bool {
        matches!(self, Side::Left | Side::Top)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Leaf(PaneId),
    Split { axis: Axis, ratio: f32, expanded: Option<PaneId>, a: Box<Node>, b: Box<Node> },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Splitter {
    pub rect: Rect,
    pub axis: Axis,
    pub path: Vec<bool>,
    pub span: Rect,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    pub panes: Vec<(PaneId, Rect)>,
    pub splitters: Vec<Splitter>,
    pub headers: Vec<PaneId>,
    pub stack_headers: Vec<(PaneId, Rect)>,
}

#[cfg(test)]
thread_local! { pub(crate) static COPIES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

impl Node {
    pub(crate) fn combine_tabs(first: Node, rest: impl ExactSizeIterator<Item = Node>) -> Node {
        fn join(roots: &mut impl Iterator<Item = Node>, count: usize, balanced: bool) -> Node {
            if count == 1 { return roots.next().unwrap(); }
            let left = if balanced { count / 2 } else { count - 1 };
            Node::Split {
                axis: Axis::Horizontal, expanded: None, ratio: left as f32 / count as f32,
                a: Box::new(join(roots, left, balanced)),
                b: Box::new(join(roots, count - left, balanced)),
            }
        }
        let count = rest.len() + 1;
        join(&mut std::iter::once(first).chain(rest), count, count > 20)
    }

    pub fn panes(&self) -> Vec<PaneId> {
        let mut out = Vec::new();
        self.collect(&mut out);
        out
    }

    pub fn find_pane<T>(&self, f: &mut impl FnMut(PaneId) -> Option<T>) -> Option<T> {
        match self {
            Node::Leaf(id) => f(*id),
            Node::Split { a, b, .. } => a.find_pane(f).or_else(|| b.find_pane(f)),
        }
    }

    pub fn any_pane(&self, mut f: impl FnMut(PaneId) -> bool) -> bool {
        self.find_pane(&mut |id| f(id).then_some(())).is_some()
    }

    pub(crate) fn collect(&self, out: &mut Vec<PaneId>) {
        match self {
            Node::Leaf(id) => out.push(*id),
            Node::Split { a, b, .. } => {
                a.collect(out);
                b.collect(out);
            }
        }
    }

    pub fn contains(&self, pane: PaneId) -> bool {
        match self {
            Node::Leaf(id) => *id == pane,
            Node::Split { a, b, .. } => a.contains(pane) || b.contains(pane),
        }
    }

    pub fn split(&mut self, pane: PaneId, side: Side, new: PaneId) -> bool {
        self.split_tree(pane, side, Node::Leaf(new))
    }

    fn leaf_mut(&mut self, pane: PaneId) -> Option<&mut Node> {
        match self {
            Node::Leaf(id) => (*id == pane).then_some(self),
            Node::Split { a, b, .. } => a.leaf_mut(pane).or_else(|| b.leaf_mut(pane)),
        }
    }

    pub fn split_tree(&mut self, pane: PaneId, side: Side, new: Node) -> bool {
        let Some(leaf) = self.leaf_mut(pane) else { return false };
        let (old, fresh) = (Box::new(Node::Leaf(pane)), Box::new(new));
        let (a, b) = if side.before() { (fresh, old) } else { (old, fresh) };
        *leaf = Node::Split { expanded: None, axis: side.axis(), ratio: 0.5, a, b };
        true
    }

    pub(crate) fn replace_pane(&mut self, old: PaneId, new: PaneId) {
        if let Some(leaf) = self.leaf_mut(old) {
            *leaf = Node::Leaf(new);
        }
    }

    pub fn swap_panes(&mut self, first: PaneId, second: PaneId) -> bool {
        if first == second || !self.contains(first) || !self.contains(second) {
            return false;
        }
        self.swap_ids(first, second);
        true
    }

    fn swap_ids(&mut self, first: PaneId, second: PaneId) {
        match self {
            Node::Leaf(id) if *id == first => *id = second,
            Node::Leaf(id) if *id == second => *id = first,
            Node::Leaf(_) => {}
            Node::Split { a, b, .. } => {
                a.swap_ids(first, second);
                b.swap_ids(first, second);
            }
        }
    }

    pub fn move_pane(&mut self, pane: PaneId, target: PaneId, side: Side) -> bool {
        if pane == target || !self.contains(target) || !self.remove(pane) {
            return false;
        }
        self.split(target, side, pane)
    }

    pub fn remove(&mut self, pane: PaneId) -> bool {
        let Node::Split { a, b, .. } = self else { return false };
        if **a == Node::Leaf(pane) {
            *self = std::mem::replace(&mut **b, Node::Leaf(0));
            return true;
        }
        if **b == Node::Leaf(pane) {
            *self = std::mem::replace(&mut **a, Node::Leaf(0));
            return true;
        }
        a.remove(pane) || b.remove(pane)
    }

    pub(crate) fn equalize(&mut self) -> usize {
        let Node::Split { ratio, a, b, .. } = self else { return 1 };
        let left = a.equalize();
        let total = left + b.equalize();
        *ratio = left as f32 / total as f32;
        total
    }

    pub fn set_ratio(&mut self, path: &[bool], ratio: f32) {
        let Node::Split { ratio: r, a, b, .. } = self else { return };
        match path.split_first() {
            None => *r = ratio.clamp(0.05, 0.95),
            Some((false, rest)) => a.set_ratio(rest, ratio),
            Some((true, rest)) => b.set_ratio(rest, ratio),
        }
    }

    pub fn nudge(&mut self, pane: PaneId, axis: Axis, delta: f32) -> bool {
        let Node::Split { axis: own, ratio, a, b, expanded: None } = self else { return false };
        if a.nudge(pane, axis, delta) || b.nudge(pane, axis, delta) {
            return true;
        }
        if *own != axis || !(a.contains(pane) || b.contains(pane)) {
            return false;
        }
        *ratio = (*ratio + delta).clamp(0.05, 0.95);
        true
    }

    pub fn reading_order(&self, area: Rect) -> Vec<PaneId> {
        let mut panes = self.layout(area, 0.0).panes;
        panes.sort_by(|(_, a), (_, b)| a.y.total_cmp(&b.y).then_with(|| a.x.total_cmp(&b.x)));
        panes.into_iter().map(|(pane, _)| pane).collect()
    }

    pub fn layout(&self, r: Rect, gap: f32) -> Layout {
        self.layout_scaled(r, gap, 1.0)
    }

    pub fn layout_scaled(&self, r: Rect, gap: f32, scale: f32) -> Layout {
        let mut out = Layout::default();
        self.layout_into(r, gap, scale, &mut out);
        out
    }

    pub(crate) fn layout_into(&self, r: Rect, gap: f32, scale: f32, out: &mut Layout) {
        out.panes.clear();
        out.headers.clear();
        out.stack_headers.clear();
        let mut used = 0;
        self.place(r, gap, scale, &mut Vec::new(), out, &mut used);
        out.splitters.truncate(used);
    }

    fn place(&self, r: Rect, gap: f32, scale: f32, path: &mut Vec<bool>, out: &mut Layout, used: &mut usize) {
        match self {
            Node::Leaf(id) => out.panes.push((*id, r)),
            Node::Split { expanded: Some(expanded), .. } => {
                let panes = self.panes();
                let expanded = if panes.contains(expanded) { *expanded } else { panes[0] };
                let header = (26.0 * scale).round().min(r.h / panes.len() as f32);
                let mut y = r.y;
                for pane in panes.iter().copied() {
                    let h = if pane == expanded { (r.h - header * (panes.len() - 1) as f32).max(0.0) } else { out.headers.push(pane); header };
                    out.stack_headers.push((pane, Rect::new(r.x, y, r.w, header)));
                    out.panes.push((pane, Rect::new(r.x, y, r.w, h)));
                    y += h;
                }
            }
            Node::Split { axis, ratio, a, b, expanded: None } => {
                let (ra, rs, rb) = match axis {
                    Axis::Horizontal => {
                        let gap = gap.min(r.w);
                        let wa = ((r.w - gap) * ratio).round().max(0.0);
                        (Rect::new(r.x, r.y, wa, r.h), Rect::new(r.x + wa, r.y, gap, r.h), Rect::new(r.x + wa + gap, r.y, (r.w - wa - gap).max(0.0), r.h))
                    }
                    Axis::Vertical => {
                        let gap = gap.min(r.h);
                        let ha = ((r.h - gap) * ratio).round().max(0.0);
                        (Rect::new(r.x, r.y, r.w, ha), Rect::new(r.x, r.y + ha, r.w, gap), Rect::new(r.x, r.y + ha + gap, r.w, (r.h - ha - gap).max(0.0)))
                    }
                };
                #[cfg(test)]
                COPIES.set(COPIES.get() + path.len());
                if let Some(splitter) = out.splitters.get_mut(*used) {
                    splitter.rect = rs;
                    splitter.axis = *axis;
                    splitter.path.clone_from(path);
                    splitter.span = r;
                } else {
                    out.splitters.push(Splitter { rect: rs, axis: *axis, path: path.clone(), span: r });
                }
                *used += 1;
                path.push(false);
                a.place(ra, gap, scale, path, out, used);
                path.pop();
                path.push(true);
                b.place(rb, gap, scale, path, out, used);
                path.pop();
            }
        }
    }
}

pub fn neighbor(layout: &Layout, from: PaneId, side: Side) -> Option<PaneId> {
    let (_, r) = *layout.panes.iter().find(|(id, _)| *id == from)?;
    let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
    layout
        .panes
        .iter()
        .filter(|(id, _)| *id != from)
        .filter(|(_, o)| match side {
            Side::Left => o.right() <= r.x + 1.0 && o.bottom() > r.y && o.y < r.bottom(),
            Side::Right => o.x >= r.right() - 1.0 && o.bottom() > r.y && o.y < r.bottom(),
            Side::Top => o.bottom() <= r.y + 1.0 && o.right() > r.x && o.x < r.right(),
            Side::Bottom => o.y >= r.bottom() - 1.0 && o.right() > r.x && o.x < r.right(),
        })
        .min_by(|(_, a), (_, b)| {
            let d = |o: &Rect| {
                let (ox, oy) = (o.x + o.w / 2.0, o.y + o.h / 2.0);
                (ox - cx).abs() + (oy - cy).abs()
            };
            d(a).total_cmp(&d(b))
        })
        .map(|(id, _)| *id)
}

#[cfg(test)]
#[path = "../test/panes.rs"]
mod tests;
