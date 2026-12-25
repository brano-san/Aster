use super::{index, Action, Rect, Role, Text, Widget};
use aster_core::accessibility::{Document, TextLine};
use aster_platform::text_index::{Index, Points};
use std::sync::{Arc, OnceLock};

pub(super) struct Indexed {
    text: Document,
    index: OnceLock<Index>,
    boundaries: [OnceLock<Points>; 9],
}

impl Indexed {
    pub(super) fn new(text: Document) -> Self {
        Self { text, index: OnceLock::new(), boundaries: Default::default() }
    }

    fn index(&self) -> &Index {
        self.index.get_or_init(|| Index::new(&self.value))
    }
}

impl std::ops::Deref for Indexed {
    type Target = Text;
    fn deref(&self) -> &Text { &self.text }
}
use std::collections::HashMap;
use unicode_segmentation::UnicodeSegmentation;
use zbus::interface;

pub(super) struct AccessibleText(pub(super) Widget);

#[interface(name = "org.a11y.atspi.Text")]
impl AccessibleText {
    #[zbus(property)]
    fn character_count(&self) -> i32 {
        self.read(|text| index(text.index().len))
    }

    #[zbus(property)]
    fn caret_offset(&self) -> i32 {
        self.read(|text| text.caret).map_or(-1, index)
    }

    fn get_text(&self, start: i32, end: i32) -> String {
        self.read(|text| text_slice(text, start, end).to_owned())
    }

    fn get_character_at_offset(&self, offset: i32) -> i32 {
        self.read(|text| {
            text.value[text.index().byte(&text.value, offset as usize)..].chars().next()
                .map_or(0, |ch| ch as i32)
        })
    }

    #[zbus(out_args("text", "startOffset", "endOffset"))]
    fn get_string_at_offset(&self, offset: i32, granularity: u32) -> (String, i32, i32) {
        self.read(|text| string_at(text, offset, granularity))
    }

    #[zbus(out_args("text", "startOffset", "endOffset"))]
    fn get_text_at_offset(&self, offset: i32, boundary: u32) -> (String, i32, i32) {
        self.read(|text| legacy(text, offset, boundary, 0))
    }

    #[zbus(out_args("text", "startOffset", "endOffset"))]
    fn get_text_before_offset(&self, offset: i32, boundary: u32) -> (String, i32, i32) {
        self.read(|text| legacy(text, offset, boundary, -1))
    }

    #[zbus(out_args("text", "startOffset", "endOffset"))]
    fn get_text_after_offset(&self, offset: i32, boundary: u32) -> (String, i32, i32) {
        self.read(|text| legacy(text, offset, boundary, 1))
    }

    fn get_n_selections(&self) -> i32 {
        i32::from(self.read(|text| text.selection.is_some()))
    }

    #[zbus(out_args("startOffset", "endOffset"))]
    fn get_selection(&self, selection: i32) -> (i32, i32) {
        if selection != 0 {
            return (-1, -1);
        }
        self.read(|text| text.selection)
            .map_or((-1, -1), |(start, end)| (index(start), index(end)))
    }

    fn add_selection(&self, start: i32, end: i32) -> bool {
        start < end && self.select(start, end, false)
    }

    fn set_selection(&self, selection: i32, start: i32, end: i32) -> bool {
        selection == 0 && self.select(start, end, true)
    }

    fn remove_selection(&self, selection: i32) -> bool {
        selection == 0
            && self.0.apply(|node| {
                let text = node.text.as_ref()?;
                let (start, _) = text.selection?;
                let caret = text.caret.unwrap_or(start);
                Some(Action::SelectText {
                    node: node.id,
                    start: caret,
                    end: caret,
                })
            })
    }

    fn set_caret_offset(&self, _offset: i32) -> bool {
        false
    }

    #[zbus(out_args("x", "y", "width", "height"))]
    fn get_character_extents(&self, offset: i32, coords: u32) -> (i32, i32, i32, i32) {
        self.get_range_extents(offset, offset.saturating_add(1), coords)
    }

    #[zbus(out_args("x", "y", "width", "height"))]
    fn get_range_extents(&self, start: i32, end: i32, coords: u32) -> (i32, i32, i32, i32) {
        self.read(|text| range_bounds(text, start, end))
            .map_or((-1, -1, 0, 0), |bounds| self.0.extents(bounds, coords))
    }

    fn get_offset_at_point(&self, x: i32, y: i32, coords: u32) -> i32 {
        let Some((dx, dy)) = self.0.origin(coords) else {
            return -1;
        };
        let (x, y) = (x as f32 - dx, y as f32 - dy);
        self.read(|text| {
            text.lines
                .iter()
                .find(|line| line.bounds.contains(x, y))
                .map(|line| {
                    let relative_x = x - line.bounds.x;
                    let last = line
                        .offsets
                        .partition_point(|&boundary| boundary <= relative_x)
                        .saturating_sub(1);
                    line.start
                        + line
                            .offsets
                            .get(last)
                            .map_or(0, |x| line.offsets.partition_point(|boundary| boundary < x))
                })
        })
        .map_or(-1, index)
    }

    fn get_attribute_value(&self, _offset: i32, _attribute: &str) -> &str {
        ""
    }

    #[zbus(out_args("attributes", "startOffset", "endOffset"))]
    fn get_attributes(&self, _offset: i32) -> (HashMap<String, String>, i32, i32) {
        (HashMap::new(), 0, self.character_count())
    }

    #[zbus(out_args("attributes", "startOffset", "endOffset"))]
    fn get_attribute_run(
        &self,
        offset: i32,
        _include_defaults: bool,
    ) -> (HashMap<String, String>, i32, i32) {
        self.get_attributes(offset)
    }

    fn scroll_substring_to(&self, start_offset: i32, end_offset: i32, scroll_type: u32) -> bool {
        self.read(|text| {
            let Some((offset, top)) = scroll_target(text.index().len, start_offset, end_offset, scroll_type) else { return false };
            self.0.apply(|node| {
                (node.role == Role::Terminal && std::ptr::eq(&**node.text.as_ref()?, &**text))
                    .then_some(Action::RevealText { node: node.id, offset, top })
            })
        })
    }

    fn get_default_attributes(&self) -> HashMap<String, String> {
        HashMap::new()
    }

    fn get_default_attribute_set(&self) -> HashMap<String, String> {
        self.get_default_attributes()
    }
}

pub(super) fn scroll_target(length: usize, start: i32, end: i32, kind: u32) -> Option<(usize, Option<bool>)> {
    if start < 0 || end < start || kind > 6 || end as usize > length { return None; }
    let top = match kind { 0 | 2 => Some(true), 1 | 3 => Some(false), _ => None };
    let offset = if top == Some(false) { (end - 1).max(start) } else { start };
    Some((offset as usize, top))
}

impl AccessibleText {
    fn read<T: Default>(&self, read: impl FnOnce(&Indexed) -> T) -> T {
        let super::Object::Widget(window, id) = self.0.object else { return T::default() };
        let document = {
            let state = self.0.service.state.read().unwrap();
            let Some(text) = state.windows.get(&window).and_then(|snapshot| snapshot.tree.node(id)).and_then(|node| node.text.as_ref()) else { return T::default() };
            let mut documents = state.documents.lock().unwrap();
            documents.entry((window, id)).or_insert_with(|| Arc::new(Indexed::new(text.clone()))).clone()
        };
        read(&document)
    }

    fn select(&self, start: i32, end: i32, existing: bool) -> bool {
        if start < 0 || start > end {
            return false;
        }
        let (start, end) = (start as usize, end as usize);
        self.read(|text| {
            if end > text.index().len || text.selection.is_some() != existing { return false; }
            self.0.apply(|node| {
                (node.role == Role::Terminal && std::ptr::eq(&**node.text.as_ref()?, &**text))
                    .then_some(Action::SelectText { node: node.id, start, end })
            })
        })
    }
}

pub(super) fn text_slice(text: &Indexed, start: i32, end: i32) -> &str {
    if start < 0 || (end != -1 && end < start) {
        return "";
    }
    let start = text.index().byte(&text.value, start as usize);
    let end = if end == -1 {
        text.value.len()
    } else {
        text.index().byte(&text.value, end as usize)
    };
    &text.value[start..end]
}

pub(super) type TextChange<'a> = (usize, &'a str, &'a str);

pub(super) fn text_changes<'a>(old: &'a str, new: &'a str) -> Vec<TextChange<'a>> {
    let size = |(_, deleted, inserted): &TextChange| deleted.len() + inserted.len();
    let whole = text_change(old, new);
    if let Some(at) = scrolled_out(old, new) {
        let rest = text_change(&old[at..], new);
        if at + size(&rest) < size(&whole) { return vec![(0, &old[..at], ""), rest]; }
    }
    vec![whole]
}

fn scrolled_out(old: &str, new: &str) -> Option<usize> {
    let head = new.match_indices('\n').nth(2).map_or(new, |(end, _)| &new[..=end]);
    old.match_indices('\n').map(|(end, _)| end + 1)
        .filter(|&at| old[at..].starts_with(head))
        .take(16)
        .find(|&at| {
            let same = old[at..].bytes().zip(new.bytes()).take_while(|(left, right)| left == right).count();
            same * 2 >= old.len() - at
        })
}

fn text_change<'a>(old: &'a str, new: &'a str) -> TextChange<'a> {
    let mut prefix_chars = 0;
    let mut prefix_bytes = 0;
    for (left, _) in old
        .chars()
        .zip(new.chars())
        .take_while(|(left, right)| left == right)
    {
        prefix_chars += 1;
        prefix_bytes += left.len_utf8();
    }
    let (old, new) = (&old[prefix_bytes..], &new[prefix_bytes..]);
    let suffix: usize = old
        .chars()
        .rev()
        .zip(new.chars().rev())
        .take_while(|(left, right)| left == right)
        .map(|(ch, _)| ch.len_utf8())
        .sum();
    (
        prefix_chars,
        &old[..old.len() - suffix],
        &new[..new.len() - suffix],
    )
}

fn segment_bounds<'a>(
    chunks: impl Iterator<Item = &'a str> + 'a,
) -> impl Iterator<Item = (usize, usize)> + 'a {
    chunks.scan(0, |start, chunk| {
        let end = *start + chunk.chars().count();
        let range = (*start, end);
        *start = end;
        Some(range)
    })
}

impl Indexed {
    fn offsets(&self, kind: usize, base: usize) -> impl Iterator<Item = usize> + '_ {
        let length = self.index().len;
        let tail = &self.value[self.index().byte(&self.value, base)..];
        let parts: Box<dyn Iterator<Item = usize> + '_> = match kind {
            1 | 2 => {
                let mut start = base;
                Box::new(tail.split_word_bounds().filter_map(move |chunk| {
                    let end = start + chunk.chars().count();
                    let at = if kind == 1 { start } else { end };
                    start = end;
                    chunk.unicode_words().next().map(|_| at)
                }))
            }
            3 | 4 | 8 => Box::new(segment_bounds(tail.split_sentence_bounds()).map(move |(_, end)| base + end)),
            5 | 6 if !self.lines.is_empty() => {
                let at = self.lines.partition_point(|line| line.end <= base);
                Box::new(self.lines[at..].iter().map(move |line| if kind == 5 { line.start } else { line.end }))
            }
            5 | 6 | 9 => Box::new(segment_bounds(tail.split_inclusive('\n')).map(move |(_, end)| base + end)),
            7 => Box::new(segment_bounds(tail.split_word_bounds()).map(move |(_, end)| base + end)),
            _ => unreachable!(),
        };
        #[cfg(test)]
        let parts = parts.inspect(|_| STEPS.set(STEPS.get() + 1));
        parts.filter(move |&offset| offset > base && offset < length).chain([length])
    }

    fn segment(&self, kind: usize, position: usize, direction: i32) -> Option<(usize, usize)> {
        let split = self.boundaries[kind - 1].get_or_init(|| {
            Points::new(self.index().len, self.offsets(kind, 0), if kind == 7 { 1_310_720 } else { 65536 })
        });
        let resume = |base| self.offsets(kind, base);
        let at = split.before(position, resume).checked_add_signed(direction as isize)?;
        Some((split.at(at, resume)?, split.at(at + 1, resume)?))
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static STEPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn slice_bounds(text: &Indexed, range: Option<(usize, usize)>) -> (String, i32, i32) {
    range.map_or_else(
        || (String::new(), -1, -1),
        |(start, end)| {
            let (start, end) = (index(start), index(end));
            (text_slice(text, start, end).to_owned(), start, end)
        },
    )
}

pub(super) fn string_at(text: &Indexed, offset: i32, granularity: u32) -> (String, i32, i32) {
    if offset < 0 {
        return (String::new(), -1, -1);
    }
    let offset = offset as usize;
    let range = match granularity {
        0 => (offset < text.index().len).then_some((offset, offset + 1)),
        1 => text.segment(7, offset, 0),
        2 => text.segment(8, offset, 0),
        3 if !text.lines.is_empty() => text.lines.get(text.lines.partition_point(|line| line.end <= offset))
            .filter(|line| line.start <= offset).map(|line| (line.start, line.end)),
        3 | 4 => text.segment(9, offset, 0),
        _ => None,
    };
    slice_bounds(text, range)
}

pub(super) fn legacy(text: &Indexed, offset: i32, boundary: u32, direction: i32) -> (String, i32, i32) {
    let length = text.index().len;
    if offset < 0 || offset as usize > length {
        return (String::new(), -1, -1);
    }
    let range = if boundary == 0 {
        let offset = offset.saturating_add(direction);
        (0..index(length))
            .contains(&offset)
            .then(|| (offset as usize, offset as usize + 1))
    } else {
        if boundary > 6 { return (String::new(), -1, -1); }
        text.segment(boundary as usize, offset as usize, direction)
    };
    slice_bounds(text, range)
}

pub(super) fn range_bounds(text: &Indexed, start: i32, end: i32) -> Option<Rect> {
    if start < 0 || (end != -1 && end < start) {
        return None;
    }
    let start = start as usize;
    let end = if end == -1 {
        text.index().len
    } else {
        end as usize
    };
    let first = text.lines.partition_point(|line| line.end <= start);
    if start == end {
        let line = text.lines.get(first).filter(|line| line.start <= start)
            .or_else(|| text.lines.last().filter(|line| line.end == start))?;
        return Some(line_bounds(line, start, start));
    }
    text.lines[first..]
        .iter()
        .take_while(|line| line.start < end)
        .map(|line| line_bounds(line, start, end))
        .reduce(|first, last| {
            let x = first.x.min(last.x);
            let y = first.y.min(last.y);
            Rect::new(
                x,
                y,
                first.right().max(last.right()) - x,
                first.bottom().max(last.bottom()) - y,
            )
        })
}

fn line_bounds(line: &TextLine, start: usize, end: usize) -> Rect {
    let bounds = line.bounds;
    let at = |offset: usize| {
        line.offsets
            .get(offset.clamp(line.start, line.end) - line.start)
    };
    let (Some(&left), Some(&right)) = (at(start), at(end)) else {
        return bounds;
    };
    let right = if start < end && at(end - 1) == Some(&right) {
        line.offsets
            .iter()
            .copied()
            .find(|offset| *offset > right)
            .unwrap_or(right)
    } else {
        right
    };
    let (left, right) = (left.clamp(0., bounds.w), right.clamp(0., bounds.w));
    Rect::new(bounds.x + left, bounds.y, (right - left).max(0.), bounds.h)
}
