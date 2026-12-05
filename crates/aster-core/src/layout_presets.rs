use crate::app::App;
use crate::i18n::t;
use crate::panes::{Axis, Node, PaneId};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Preset {
    Main,
    Grid,
    Columns,
    Rows,
}

pub(crate) const PRESETS: [Preset; 4] = [Preset::Main, Preset::Grid, Preset::Columns, Preset::Rows];

impl Preset {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Main => t("Main pane with a stack"),
            Self::Grid => t("Grid"),
            Self::Columns => t("Columns"),
            Self::Rows => t("Rows"),
        }
    }
}

fn chain(mut nodes: Vec<Node>, axis: Axis) -> Option<Node> {
    if nodes.len() <= 1 {
        return nodes.pop();
    }
    let count = nodes.len();
    let first = nodes.remove(0);
    let rest = chain(nodes, axis)?;
    Some(Node::Split { expanded: None, axis, ratio: 1.0 / count as f32, a: Box::new(first), b: Box::new(rest) })
}

pub(crate) fn arrange(panes: &[PaneId], preset: Preset) -> Option<Node> {
    let leaves = || panes.iter().map(|&id| Node::Leaf(id)).collect::<Vec<_>>();
    match preset {
        Preset::Columns => chain(leaves(), Axis::Horizontal),
        Preset::Rows => chain(leaves(), Axis::Vertical),
        Preset::Main => {
            let (first, rest) = panes.split_first()?;
            if rest.is_empty() {
                return Some(Node::Leaf(*first));
            }
            let mut stack = chain(rest.iter().map(|&id| Node::Leaf(id)).collect(), Axis::Vertical)?;
            if let Node::Split { expanded, .. } = &mut stack { *expanded = Some(rest[0]); }
            Some(Node::Split { expanded: None, axis: Axis::Horizontal, ratio: 0.6, a: Box::new(Node::Leaf(*first)), b: Box::new(stack) })
        }
        Preset::Grid => {
            let columns = (panes.len() as f32).sqrt().ceil().max(1.0) as usize;
            let rows = panes.chunks(columns).map(|row| chain(row.iter().map(|&id| Node::Leaf(id)).collect(), Axis::Horizontal)).collect::<Option<Vec<_>>>()?;
            chain(rows, Axis::Vertical)
        }
    }
}

impl App {
    pub(crate) fn cycle_layout(&mut self) {
        if self.focused_pane().is_some_and(|p| self.multiplexers.routes.contains_key(&p)) { return; }
        let Some(tab) = self.tabs.get(self.active) else { return };
        let panes = tab.root.panes();
        if panes.len() < 2 {
            return;
        }
        let start = tab.layout_preset.map_or(0, |index| index + 1);
        let current = tab.root.clone();
        let chosen = (0..PRESETS.len()).map(|step| (start + step) % PRESETS.len())
            .find_map(|index| arrange(&panes, PRESETS[index]).filter(|node| *node != current).map(|node| (index, node)));
        let Some((index, node)) = chosen else { return };
        let tab = &mut self.tabs[self.active];
        tab.root = node;
        tab.root.reveal_stack(tab.focus);
        tab.zoomed = None;
        tab.layout_preset = Some(index);
        let label = PRESETS[index].label().to_owned();
        self.tab_toast = Some(crate::notices::Toast::new(label, self.clock(), crate::app::TOAST, false));
        self.dirty = true;
    }
}

#[cfg(test)]
#[path = "../test/layout_presets.rs"]
mod tests;
