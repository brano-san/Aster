use crate::app::{App, Metrics};
use crate::i18n::t;
use crate::overlay::{Overlay, OverlayKind};
use crate::panes::PaneId;
use crate::pointer::Owner;
use aster_gfx::render::Rect;
use aster_vt::{CursorShape, Flags, SelectionType, Side, Terminal};
use std::hash::{DefaultHasher, Hash, Hasher};

mod layers;
mod settings;

pub type NodeId = u64;
pub const ROOT: NodeId = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Window,
    TabList,
    Tab,
    Terminal,
    Dialog,
    Edit,
    List,
    ListItem,
    Button,
    CheckBox,
    MenuItem,
    ComboBox,
    Group,
    Label,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tree {
    pub announcement: Option<(u64, NodeId, String)>,
    pub nodes: Vec<Node>,
    pub focus: Option<NodeId>,
}

impl Tree {
    pub fn fresh_announcement(&self, last: &mut Option<u64>) -> Option<(NodeId, &str)> {
        let (serial, id, text) = self.announcement.as_ref()?;
        if self.focus != Some(*id) || *last == Some(*serial) { return None; }
        *last = Some(*serial);
        Some((*id, text))
    }

    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.iter().find(|node| node.id == id)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub id: NodeId,
    pub parent: Option<NodeId>,
    pub role: Role,
    pub name: String,
    pub bounds: Rect,
    pub focusable: bool,
    pub selected: bool,
    pub invokable: bool,
    pub text: Option<Document>,
    pub control: Option<Box<Control>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Control {
    pub description: String,
    pub checked: Option<bool>,
    pub disabled: bool,
    pub protected: bool,
    pub settable: bool,
    pub expanded: Option<bool>,
}

static PLAIN: Control = Control { description: String::new(), checked: None, disabled: false, protected: false, settable: false, expanded: None };

#[derive(Clone, Debug)]
pub struct Document(std::sync::Arc<Text>);

impl From<Text> for Document {
    fn from(text: Text) -> Self { Self(std::sync::Arc::new(text)) }
}

impl std::ops::Deref for Document {
    type Target = Text;
    fn deref(&self) -> &Text { &self.0 }
}

impl PartialEq for Document {
    fn eq(&self, other: &Self) -> bool { std::sync::Arc::ptr_eq(&self.0, &other.0) || self.0 == other.0 }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Text {
    pub value: String,
    pub selection: Option<(usize, usize)>,
    pub caret: Option<usize>,
    pub lines: Vec<TextLine>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextLine {
    pub start: usize,
    pub end: usize,
    pub bounds: Rect,
    pub offsets: Vec<f32>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Focus(NodeId),
    Invoke(NodeId),
    SelectItem(NodeId),
    Toggle(NodeId),
    Expand(NodeId, bool),
    SetValue(NodeId, String),
    SelectText { node: NodeId, start: usize, end: usize },
    RevealText { node: NodeId, offset: usize, top: Option<bool> },
}

const TABS: NodeId = 2;
const PALETTE: NodeId = 3;
const PALETTE_INPUT: NodeId = 4;
const PALETTE_RESULTS: NodeId = 5;
const SEARCH: NodeId = 6;
const SEARCH_INPUT: NodeId = 7;

impl Node {
    fn new(id: NodeId, parent: Option<NodeId>, role: Role, name: impl Into<String>, bounds: Rect) -> Self {
        Self { id, parent, role, name: name.into(), bounds, focusable: false, selected: false, invokable: false, text: None, control: None }
    }

    pub fn control(&self) -> &Control { self.control.as_deref().unwrap_or(&PLAIN) }

    fn control_mut(&mut self) -> &mut Control { self.control.get_or_insert_default() }

    fn describe(&mut self, description: String) {
        if !description.is_empty() { self.control_mut().description = description; }
    }

    fn disable(&mut self) {
        self.invokable = false;
        self.focusable = false;
        self.control_mut().disabled = true;
    }

    fn edit(id: NodeId, parent: NodeId, name: &str, bounds: Rect, value: &str, positions: Option<(usize, usize)>) -> Self {
        let mut node = Self::new(id, Some(parent), Role::Edit, name, bounds);
        let end = value.chars().count();
        let (anchor, caret) = positions.map_or((end, end), |(anchor, cursor)| (value[..anchor].chars().count(), value[..cursor].chars().count()));
        node.focusable = true;
        node.text = Some(Text { value: value.into(), selection: (anchor != caret).then(|| (anchor.min(caret), anchor.max(caret))), caret: Some(caret), lines: vec![TextLine { start: 0, end, bounds, offsets: Vec::new() }] }.into());
        node
    }

    fn secret(id: NodeId, parent: NodeId, name: &str, bounds: Rect, typed: usize) -> Self {
        let mut node = Self::edit(id, parent, name, bounds, &"•".repeat(typed), None);
        node.control_mut().protected = true;
        node
    }
}

fn tab_id(key: u64) -> NodeId { (key << 4) | 8 }

fn terminal_id(pane: PaneId) -> NodeId { (pane << 4) | 9 }

fn hashed(space: u64, value: impl Hash) -> NodeId {
    let mut hash = DefaultHasher::new();
    value.hash(&mut hash);
    (hash.finish() << 4) | space
}

fn result_id(overlay: &Overlay, item: usize) -> NodeId {
    hashed(10, (overlay.opened_at, item, &overlay.items[item].action, &overlay.items[item].value))
}

fn clipped(bounds: Rect, clip: Rect) -> Rect {
    let x = bounds.x.max(clip.x);
    let y = bounds.y.max(clip.y);
    Rect::new(x, y, (bounds.right().min(clip.right()) - x).max(0.0), (bounds.bottom().min(clip.bottom()) - y).max(0.0))
}

#[derive(PartialEq)]
struct Geometry { size: aster_vt::Size, offset: usize, bounds: Rect, metrics: Metrics }

struct CachedDocument {
    source: std::sync::Weak<aster_vt::FairMutex<Terminal>>,
    geometry: Geometry,
    seq: u64,
    output: u64,
    at: std::time::Instant,
    document: Document,
    first: i32,
    byte_ends: Vec<usize>,
    coordinates: (u64, i64),
    history_selected: bool,
}

impl CachedDocument {
    fn selection(&self, term: &Terminal, start: usize, end: usize) -> Vec<(usize, usize)> {
        let lines = &self.document.lines;
        let begin = lines.partition_point(|line| line.end <= start);
        let limit = lines.partition_point(|line| line.start < end);
        let span = |i: usize| {
            let byte = self.byte_ends[i];
            let newline = byte > 0 && self.document.value.as_bytes()[byte - 1] == b'\n';
            let line = &lines[i];
            let stop = line.end.saturating_sub(usize::from(newline)).min(end);
            let from = line.start.max(start);
            (from < stop).then(|| (i, from - line.start, stop - line.start - 1))
        };
        let Some((a, first, _)) = (begin..limit).find_map(span) else { return Vec::new() };
        let (b, _, last) = (begin..limit).rev().find_map(span).unwrap();
        let col = |i: usize, index: usize| {
            let at = self.first + i as i32;
            let mut offset = 0;
            let mut result = None;
            term.buffer_cells(at, at, |visible| {
                if visible.cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) { return; }
                let next = offset + 1 + visible.cell.zerowidth().map_or(0, |extra| extra.len());
                if (offset..next).contains(&index) { result = Some(visible.col); }
                offset = next;
            });
            result
        };
        match (col(a, first), col(b, last)) {
            (Some(x), Some(_)) if a == b && first == last => vec![(a, x)],
            (Some(x), Some(y)) => vec![(a, x), (b, y)],
            _ => Vec::new(),
        }
    }

    fn history_line(&self, at: i32) -> Option<(&str, usize)> {
        let index = usize::try_from(at - self.first).ok()?;
        if index + 1 >= self.byte_ends.len() { return None; }
        let begin = if index == 0 { 0 } else { self.byte_ends[index - 1] };
        let row = &self.document.lines[index];
        Some((&self.document.value[begin..self.byte_ends[index]], row.end - row.start))
    }
}

#[derive(Default)]
pub(crate) struct DocumentCache {
    cached: Option<CachedDocument>,
    pub(crate) due: Option<std::time::Instant>,
}

impl DocumentCache {
    fn stale_text(&self, source: &crate::app::Shared, term: &mut Terminal) -> bool {
        self.cached.as_ref().is_some_and(|old| !old.source.ptr_eq(&std::sync::Arc::downgrade(source))
            || old.first != Projection::first(term) || old.output != term.output_seq() || old.geometry.size != term.size() || old.coordinates != term.history_coordinates())
    }

    fn current(&self, source: &crate::app::Shared, term: &Terminal, bounds: Rect, metrics: Metrics) -> Option<&CachedDocument> {
        let geometry = Geometry { size: term.size(), offset: term.display_offset(), bounds, metrics };
        self.cached.as_ref().filter(|old| old.source.ptr_eq(&std::sync::Arc::downgrade(source)) && old.geometry == geometry && old.seq == term.seq())
    }

    fn document(&mut self, source: &crate::app::Shared, bounds: Rect, metrics: Metrics, now: std::time::Instant) -> Document {
        let mut term = source.lock();
        let geometry = Geometry { size: term.size(), offset: term.display_offset(), bounds, metrics };
        let weak = std::sync::Arc::downgrade(source);
        self.due = None;
        if let Some(old) = &self.cached {
            if old.source.ptr_eq(&weak) && old.geometry == geometry {
                if old.seq == term.seq() { return old.document.clone(); }
                let due = old.at + std::time::Duration::from_millis(250);
                if old.output != term.output_seq() && now < due {
                    self.due = Some(due);
                    return old.document.clone();
                }
            }
        }
        let coordinates = term.history_coordinates();
        let history_selected = term.has_selection() && (geometry.offset != 0 || term.selected_columns(0).is_some()
            || !(1..geometry.size.rows).any(|line| term.selected_columns(line).is_some()));
        let previous = self.cached.as_ref().filter(|old| !history_selected && !old.history_selected && old.source.ptr_eq(&weak)
            && old.geometry.size == geometry.size && old.coordinates == coordinates && old.output == term.output_seq());
        let Projection { text, first, byte_ends, .. } = Projection::new(&term, bounds, metrics, 0..0, previous);
        let document = Document::from(text);
        self.cached = Some(CachedDocument { source: weak, geometry, seq: term.seq(), output: term.output_seq(), at: now, document: document.clone(),
            first, byte_ends, coordinates, history_selected });
        document
    }
}

#[derive(Default)]
pub(crate) struct Announcer {
    source: Option<(PaneId, crate::app::Shared)>,
    pub(crate) due: Option<std::time::Instant>,
    serial: u64,
    latest: Option<(u64, NodeId, String)>,
}

impl App {
    pub(crate) fn update_announcer(&mut self, now: std::time::Instant) {
        let focused = self.focused_pane().filter(|_| self.config.accessibility.announce_output && self.terminal_has_focus());
        let next = focused.and_then(|id| Some((id, self.terminal(id)?.clone())));
        let changed = match (&self.announcer.source, &next) {
            (Some((a, old)), Some((b, new))) => a != b || !std::sync::Arc::ptr_eq(old, new),
            (None, None) => false,
            _ => true,
        };
        if changed {
            if let Some((_, old)) = self.announcer.source.take() { old.lock().announce_lines(false); }
            if let Some((_, new)) = &next { new.lock().announce_lines(true); }
            self.announcer.source = next;
            self.announcer.latest = None;
            self.announcer.due = None;
        }
        let Some((id, source)) = &self.announcer.source else { return };
        let mut term = source.lock();
        if !term.has_announcement() { return; }
        let due = *self.announcer.due.get_or_insert_with(|| now + std::time::Duration::from_millis(500));
        if now >= due {
            self.announcer.serial = self.announcer.serial.wrapping_add(1);
            self.announcer.latest = Some((self.announcer.serial, terminal_id(*id), term.take_announcement()));
            self.announcer.due = None;
            self.dirty = true;
        }
        drop(term);
        self.schedule_timer_at(now);
    }

    pub fn accessibility_tree(&mut self) -> Tree {
        let window = Rect::new(0.0, 0.0, self.size.0, self.size.1);
        let mut tree = Tree { nodes: vec![Node::new(ROOT, None, Role::Window, "Aster", window)], focus: None, announcement: None };
        let focus = self.accessible_layer(&mut tree.nodes, window);
        tree.focus = focus.filter(|_| self.focused);
        tree.announcement = self.announcer.latest.as_ref().filter(|(_, node, _)| tree.focus == Some(*node)).cloned();
        tree
    }

    fn accessible_positions(&self, value: &str) -> Option<(usize, usize)> {
        self.active_field().filter(|(_, text)| *text == value).and_then(|(field, text)| self.primary.positions(field, text))
    }

    fn accessible_terminal(&self) -> Option<PaneId> {
        let uncovered = self.top_layer() == Owner::Base && self.settings.is_none() && self.files.is_none() && self.rename.is_none() && self.pane_rename.is_none();
        self.focused_pane().filter(|_| uncovered)
    }

    fn accessible_tabs(&self, nodes: &mut Vec<Node>, window: Rect) {
        if self.chrome.tabs.is_empty() {
            return;
        }
        nodes.push(Node::new(TABS, Some(ROOT), Role::TabList, t("Terminal tabs"), clipped(self.chrome.tab_bar, window)));
        for (index, (tab, slot)) in self.tabs.iter().zip(&self.chrome.tabs).enumerate() {
            let mut node = Node::new(tab_id(tab.key), Some(TABS), Role::Tab, self.tab_title(index), clipped(slot.rect, window));
            node.focusable = true;
            node.selected = index == self.active;
            node.invokable = true;
            nodes.push(node);
        }
    }

    fn accessible_overlay(&self, nodes: &mut Vec<Node>, overlay: &Overlay, window: Rect) -> Option<NodeId> {
        let geo = crate::view::presented_overlay(self, overlay);
        let name = if overlay.kind == OverlayKind::Commands { t("Command palette") } else { overlay.placeholder() };
        nodes.push(Node::new(PALETTE, Some(ROOT), Role::Dialog, name, clipped(geo.frame, window)));
        nodes.push(Node::edit(PALETTE_INPUT, PALETTE, overlay.placeholder(), clipped(geo.input, window), &overlay.query, self.accessible_positions(&overlay.query)));
        let list = clipped(geo.list, window);
        nodes.push(Node::new(PALETTE_RESULTS, Some(PALETTE), Role::List, t("Results"), list));
        for (position, rect) in geo.items {
            let item = overlay.shown[position].0;
            let mut node = Node::new(result_id(overlay, item), Some(PALETTE_RESULTS), Role::ListItem, overlay.items[item].display_label(), clipped(rect, list));
            if let Some(entry) = overlay.scheme_import.as_ref().and_then(|preview| item.checked_sub(1).and_then(|i| preview.entries.get(i))) {
                node.name = format!("{} · {}", node.name, if entry.checked { t("On") } else { t("Off") });
            }
            node.selected = position == overlay.selected;
            node.invokable = true;
            if overlay.items[item].disabled { node.disable(); }
            nodes.push(node);
        }
        Some(PALETTE_INPUT)
    }

    fn accessible_content(&mut self, nodes: &mut Vec<Node>, window: Rect) -> Option<NodeId> {
        let pane = self.accessible_terminal()?;
        let (bounds, metrics) = self.accessible_terminal_geometry(pane)?;
        let mut node = Node::new(terminal_id(pane), Some(ROOT), Role::Terminal, t("Terminal"), clipped(bounds, window));
        node.focusable = true;
        let source = self.terminal(pane)?.clone();
        let now = self.clock();
        node.text = Some(self.document_cache.document(&source, bounds, metrics, now));
        if self.document_cache.due.is_some() { self.schedule_timer_at(now); }
        let id = node.id;
        nodes.push(node);
        if let Some((bar, geo)) = self.search.as_ref().zip(self.search_geometry()) {
            nodes.push(Node::new(SEARCH, Some(ROOT), Role::Dialog, t("Search"), clipped(geo.frame, window)));
            nodes.push(Node::edit(SEARCH_INPUT, SEARCH, t("Search"), clipped(geo.field, window), &bar.query, self.accessible_positions(&bar.query)));
            Some(SEARCH_INPUT)
        } else {
            self.terminal_has_focus().then_some(id)
        }
    }

    fn accessible_terminal_geometry(&self, pane: PaneId) -> Option<(Rect, Metrics)> {
        let (_, rect) = self.layout.panes.iter().find(|(id, _)| *id == pane)?;
        let inner = crate::view::pane_inner_with(self.pane_terminal_rect(pane, *rect), self.ui(), &self.config.terminal);
        Some((inner, self.metrics?))
    }

    pub(crate) fn perform_accessibility(&mut self, action: Action) {
        match action {
            Action::Invoke(id) | Action::Focus(id) | Action::SelectItem(id) | Action::Toggle(id) | Action::Expand(id, _) | Action::SetValue(id, _) => self.activate_layer_node(id, &action),
            Action::SelectText { node, start, end } => self.accessibility_select(node, start, end),
            Action::RevealText { node, offset, top } => self.accessibility_reveal(node, offset, top),
        }
    }

    fn activate_overlay_node(&mut self, id: NodeId, action: &Action) {
        let Some(overlay) = &self.overlay else { return };
        let Some(position) = overlay.shown.iter().position(|(item, _)| result_id(overlay, *item) == id) else { return };
        if matches!(action, Action::Invoke(_)) {
            let pick = &overlay.items[overlay.shown[position].0];
            self.choose_row(overlay.kind, pick.value.clone(), pick.action.clone());
        } else if matches!(action, Action::SelectItem(_)) {
            self.overlay.as_mut().expect("overlay").select(position);
            self.preview_scheme();
            self.dirty = true;
        }
    }

    fn activate_tab_node(&mut self, id: NodeId) -> bool {
        let tab = self.tabs.iter().position(|tab| tab_id(tab.key) == id);
        if let Some(index) = tab { self.activate(index); }
        tab.is_some()
    }

    fn activate_terminal_node(&mut self, id: NodeId, action: &Action) {
        if matches!(action, Action::Focus(_)) && self.accessible_terminal().is_some_and(|pane| terminal_id(pane) == id) {
            self.close_search();
        }
    }

    fn accessibility_reveal(&mut self, node: NodeId, offset: usize, top: Option<bool>) {
        let Some(pane) = self.accessible_terminal().filter(|id| terminal_id(*id) == node) else { return };
        let Some((bounds, metrics)) = self.accessible_terminal_geometry(pane) else { return };
        let Some(source) = self.terminal(pane) else { return };
        let mut term = source.lock();
        if self.document_cache.stale_text(source, &mut term) { return; }
        let rebuilt;
        let (first, lines) = if let Some(cached) = self.document_cache.current(source, &term, bounds, metrics) {
            (cached.first, &cached.document.lines)
        } else {
            rebuilt = Projection::new(&term, bounds, metrics, 0..0, None);
            (rebuilt.first, &rebuilt.text.lines)
        };
        if lines.last().is_none_or(|line| offset > line.end) { return; }
        let row = first + lines.partition_point(|line| line.end <= offset).min(lines.len() - 1) as i32;
        let old = term.display_offset() as i32;
        let bottom = term.size().rows as i32 - 1;
        if top.is_none() && (0..=bottom).contains(&(row + old)) { return; }
        let align_top = top.unwrap_or(row + old < 0);
        let target = (if align_top { -row } else { bottom - row }).clamp(0, term.history() as i32);
        term.scroll(aster_vt::Scroll::Delta(target - old));
        drop(term);
        self.dirty = true;
    }

    fn accessibility_select(&mut self, node: NodeId, start: usize, end: usize) {
        let Some(pane) = self.accessible_terminal().filter(|pane| terminal_id(*pane) == node) else { return };
        let Some((bounds, metrics)) = self.accessible_terminal_geometry(pane) else { return };
        let Some(source) = self.terminal(pane) else { return };
        let mut terminal = source.lock();
        if start > end || self.document_cache.stale_text(source, &mut terminal) { return; }
        let (base, positions) = if let Some(cached) = self.document_cache.current(source, &terminal, bounds, metrics) {
            if cached.document.lines.last().is_none_or(|line| end > line.end) { return; }
            (cached.first, cached.selection(&terminal, start, end))
        } else {
            let projection = Projection::new(&terminal, bounds, metrics, start..end, None);
            if projection.text.lines.last().is_none_or(|line| end > line.end) { return; }
            (projection.first, projection.positions)
        };
        if start == end {
            terminal.clear_selection();
        } else {
            let Some(&(line, col)) = positions.first() else { return };
            let point = |line: usize, col| aster_vt::Point::new(aster_vt::Line(base + line as i32), aster_vt::Column(col));
            let first = point(line, col);
            let last = positions.last().map_or(first, |&(line, col)| point(line, col));
            terminal.start_selection(SelectionType::Simple, first, Side::Left);
            terminal.update_selection(last, Side::Right);
        }
        drop(terminal);
        self.dirty = true;
    }
}

#[derive(Default)]
struct Row {
    cells: Vec<CellText>,
    wrapped: bool,
}

struct CellText {
    character: char,
    col: usize,
    width: usize,
    selected: bool,
}

struct Projection {
    first: i32,
    text: Text,
    positions: Vec<(usize, usize)>,
    byte_ends: Vec<usize>,
}

impl Projection {
    fn first(terminal: &Terminal) -> i32 {
        (terminal.size().rows as i32 - 10_000).max(-(terminal.history() as i32)).min(-(terminal.display_offset() as i32))
    }

    fn new(terminal: &Terminal, bounds: Rect, metrics: Metrics, selected: std::ops::Range<usize>, previous: Option<&CachedDocument>) -> Self {
        let size = terminal.size();
        let cursor = terminal.cursor();
        let viewport = -(terminal.display_offset() as i32);
        let first = Self::first(terminal);
        let last = (first + 9999).min(size.rows as i32 - 1);
        let count = (last - first + 1) as usize;
        let cursor_line = (viewport - first) as usize + cursor.line;
        let mut row = Row::default();
        let mut text = Text { lines: Vec::with_capacity(count), ..Default::default() };
        if let Some(old) = previous { text.value.reserve(old.document.value.len()); }
        let mut positions = Vec::new();
        let mut byte_ends = Vec::with_capacity(count);
        let mut length = 0;
        let mut selection_ended = false;
        let bounds_at = |line: usize| {
            let at = first + line as i32;
            clipped(Rect::new(bounds.x, bounds.y + (at - viewport) as f32 * metrics.h, size.cols as f32 * metrics.w, metrics.h), bounds)
        };
        let cached = |line: usize| {
            let at = first + line as i32;
            previous.filter(|_| at < 0 && line + 1 < count && bounds_at(line).h == 0.0)?.history_line(at)
        };
        let mut append = |line: usize, row: &mut Row, reuse: Option<(&str, usize)>| {
            let line_bounds = bounds_at(line);
            if let Some((value, chars)) = reuse {
                let start = length;
                text.value.push_str(value);
                length += chars;
                text.lines.push(TextLine { start, end: length, bounds: line_bounds, offsets: Vec::new() });
                byte_ends.push(text.value.len());
                return;
            }
            if !row.wrapped {
                while row.cells.last().is_some_and(|cell| {
                    cell.character == ' ' && !cell.selected && (line != cursor_line || cursor.shape == CursorShape::Hidden || cell.col >= cursor.col)
                }) {
                    row.cells.pop();
                }
            }
            let start = length;
            if line == cursor_line && cursor.shape != CursorShape::Hidden {
                text.caret = Some(start + row.cells.partition_point(|cell| cell.col < cursor.col));
            }
            let x = |col| (col as f32 * metrics.w).min(line_bounds.w);
            let mut offsets = if line_bounds.h > 0.0 { Vec::with_capacity(row.cells.len() + 2) } else { Vec::new() };
            for cell in &row.cells {
                if cell.selected && !selection_ended {
                    let (_, end) = text.selection.get_or_insert((length, length));
                    *end = length + 1;
                } else if !cell.selected && text.selection.is_some() {
                    selection_ended = true;
                }
                text.value.push(cell.character);
                length += 1;
                if selected.contains(&(length - 1)) {
                    if positions.len() < 2 { positions.push((line, cell.col)); }
                    else { positions[1] = (line, cell.col); }
                }
                if line_bounds.h > 0.0 { offsets.push(x(cell.col)); }
            }
            let end_x = row.cells.last().map_or(0.0, |cell| x(cell.col + cell.width));
            if line_bounds.h > 0.0 { offsets.push(end_x); }
            if !row.wrapped && line + 1 < count {
                text.value.push('\n');
                length += 1;
                if line_bounds.h > 0.0 { offsets.push(end_x); }
            }
            byte_ends.push(text.value.len());
            text.lines.push(TextLine { start, end: length, bounds: line_bounds, offsets });
            row.cells.clear();
            row.wrapped = false;
        };
        let mut line = 0;
        while line < count {
            if let Some(value) = cached(line) {
                append(line, &mut row, Some(value));
                line += 1;
                continue;
            }
            let start = line;
            let end = if previous.is_none() { count } else { (line + 1..count).find(|&n| cached(n).is_some()).unwrap_or(count) };
            #[cfg(test)]
            tests::BUFFER_PASSES.set(tests::BUFFER_PASSES.get() + 1);
            terminal.buffer_cells(first + start as i32, first + end as i32 - 1, |visible| {
                if visible.col == 0 {
                    while line < start + visible.line {
                        append(line, &mut row, None);
                        line += 1;
                    }
                }
                let cell = visible.cell;
                row.wrapped |= cell.flags.contains(Flags::WRAPLINE);
                if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) { return; }
                let width = if cell.flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };
                let entry = |character| CellText { character, col: visible.col, width, selected: visible.selected };
                row.cells.push(entry(cell.c));
                if let Some(combining) = cell.zerowidth() { row.cells.extend(combining.iter().copied().map(entry)); }
            });
            while line < end {
                append(line, &mut row, None);
                line += 1;
            }
        }
        Self { first, text, positions, byte_ends }
    }
}

#[cfg(test)]
#[path = "../test/accessibility.rs"]
mod tests;
