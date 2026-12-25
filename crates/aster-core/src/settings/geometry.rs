use crate::profiles_page::TreeKind;
use crate::settings_colors::SchemeBar;
use crate::shortcut_capture::Capture;
use aster_gfx::render::Rect;
use super::catalog::{Control, SETTINGS, PROFILES, PAGES, COLORS, APPLICATION_ACTIONS, APPEARANCE, APPLICATION_SETTINGS};
use super::SettingsPage;
#[cfg(test)]
use super::record_list_work;

pub(crate) const CONTROL_WIDTH: f32 = 220.0;
pub(crate) const CONTROL_HEIGHT: f32 = 32.0;
pub(crate) const TOGGLE_WIDTH: f32 = 96.0;
pub(crate) const CARD_PAD: f32 = 16.0;
pub(crate) const CARD_TEXT: f32 = 52.0;
pub(crate) const CARD_GAP: f32 = 4.0;
pub(crate) const CARD_RADIUS: f32 = 7.0;
pub(crate) const CARD_MIN_HEIGHT: f32 = 64.0;
pub(crate) const NAME_LINE: f32 = 20.0;
pub(crate) const HINT_LINE: f32 = 16.0;

pub(crate) fn control_size(control: Control, width: f32, s: f32) -> f32 {
    (control_width(control) * s).min(width * 0.45).round()
}

pub(crate) fn card_text_width(control: Option<Control>, width: f32, s: f32) -> f32 {
    let control = control.map_or(0.0, |c| control_size(c, width, s));
    let gap = if control > 0.0 { 24.0 * s } else { 0.0 };
    (width - (CARD_TEXT + CARD_PAD) * s - control - gap).max(40.0 * s)
}

pub(crate) fn card_height(names: usize, lines: usize, s: f32) -> f32 {
    let content = (2.0 * 12.0 + NAME_LINE * names as f32 + HINT_LINE * lines as f32) * s;
    content.max(CARD_MIN_HEIGHT * s).round() + (CARD_GAP * s).round()
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Measurements {
    pub font: String,
    pub size: (f32, f32),
    pub language: &'static str,
    pub atlas: u64,
    pub selected: usize,
    pub notice: Option<String>,
    pub capture: Option<Capture>,
    pub background_failed: bool,
    pub info: Vec<(usize, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RowKind {
    Section(&'static str),
    Item(usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Row {
    pub kind: RowKind,
    pub rect: Rect,
    pub control: Rect,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SettingsGeometry {
    pub page: Rect,
    pub title: Rect,
    pub page_menu: Option<Rect>,
    pub field: Rect,
    pub clear: Rect,
    pub list: Rect,
    pub rows: Vec<Row>,
    pub pages: Vec<Rect>,
    pub suggestions: Vec<(usize, Rect)>,
    pub restart: Option<Rect>,
    pub profile_tabs: Option<[Rect; 2]>,
    pub show_hidden: Option<Rect>,
    pub height: f32,
    pub(crate) scroll: f32,
    pub(crate) scheme_bar: Option<SchemeBar>,
    pub(crate) font_sample: Option<Rect>,
    pub(crate) about: Option<Rect>,
}

#[derive(Clone, Copy)]
pub(crate) struct Scrollbar {
    pub track: Rect,
    width: f32,
    height: f32,
    pub(super) maximum: f32,
}

impl Scrollbar {
    pub(crate) fn new(track: Rect, width: f32, minimum_height: f32, maximum: f32) -> Option<Self> {
        Self::for_viewport(track, width, minimum_height, track.h, maximum)
    }

    pub(crate) fn for_viewport(track: Rect, width: f32, minimum_height: f32, viewport: f32, maximum: f32) -> Option<Self> {
        (maximum > 0.0 && track.h > 1.0).then(|| {
            let height = (track.h * viewport / (viewport + maximum)).round().max(minimum_height).min(track.h - 1.0);
            Self { track, width, height, maximum }
        })
    }

    pub(crate) fn thumb(self, scroll: f32) -> Rect {
        let x = self.track.x + (self.track.w - self.width) / 2.0;
        Rect::new(x, self.thumb_top(scroll).round(), self.width, self.height)
    }

    pub(crate) fn thumb_top(self, scroll: f32) -> f32 {
        self.track.y + (self.track.h - self.height) * (scroll / self.maximum).clamp(0.0, 1.0)
    }

    pub(crate) fn scroll_at(self, y: f32, grab: f32) -> f32 {
        ((y - self.track.y - grab) / (self.track.h - self.height)).clamp(0.0, 1.0) * self.maximum
    }
}

impl SettingsGeometry {
    pub(crate) fn scrollbar(&self, scale: f32) -> Option<Scrollbar> {
        let list = self.list;
        let track = Rect::new(list.right() + (4.0 * scale).round(), list.y, (12.0 * scale).round(), list.h);
        Scrollbar::new(track, (4.0 * scale).round(), (24.0 * scale).round(), self.height - list.h)
    }
}

pub fn control_width(control: Control) -> f32 {
    match control {
        Control::Toggle => TOGGLE_WIDTH,
        Control::ReadOnly(_) => 0.0,
        _ => CONTROL_WIDTH,
    }
}

pub(crate) fn column_widths(content: Rect, s: f32) -> (f32, f32, f32) {
    let total = (1080.0 * s).min(content.w - 32.0 * s).max(240.0 * s).round();
    let page_h = (content.h - 84.0 * s) / PAGES.len() as f32;
    let side_w = if total >= 640.0 * s && page_h >= 22.0 * s { (200.0 * s).round() } else { 0.0 };
    let gap = if side_w > 0.0 { (24.0 * s).round() } else { 0.0 };
    (total, side_w, total - side_w - gap)
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ShortcutLayout {
    pub label_width: f32,
    pub chips: Vec<(Vec<String>, Rect)>,
    pub hint_top: f32,
    pub id_width: f32,
    pub hint_lines: Vec<String>,
    pub height: f32,
}

impl ShortcutLayout {
    pub fn new(width: f32, s: f32, bindings: Vec<String>, hint: &str, mut measure: impl FnMut(&str) -> f32) -> Self {
        let pad = (14.0 * s).round();
        let inner = (width - 2.0 * pad).max(1.0);
        let wrap = |text: &str, limit: f32, measure: &mut dyn FnMut(&str) -> f32| {
            let mut lines = Vec::new();
            let mut current = String::new();
            for word in text.split_whitespace() {
                if !current.is_empty() {
                    let next = format!("{current} {word}");
                    if measure(&next) <= limit {
                        current = next;
                        continue;
                    }
                    lines.push(std::mem::take(&mut current));
                }
                current.push_str(word);
            }
            if !current.is_empty() {
                lines.push(current);
            }
            lines
        };
        let mut x = pad;
        let mut y = 0.0;
        let mut bottom = y;
        let mut chips = Vec::new();
        for text in bindings {
            let lines = if measure(&text) + 34.0 * s > inner { wrap(&text, inner - 34.0 * s, &mut measure) } else { vec![text] };
            let w = (lines.iter().map(|l| measure(l)).fold(0.0, f32::max) + 34.0 * s).ceil().min(inner);
            if x + w > width - pad && x > pad {
                x = pad;
                y = bottom + 5.0 * s;
            }
            let r = Rect::new(x, y, w, (6.0 + lines.len() as f32 * 16.0) * s);
            chips.push((lines, r));
            bottom = bottom.max(r.bottom());
            x = r.right() + 5.0 * s;
        }
        let mut label_width = inner;
        for group in chips.chunk_by_mut(|a, b| a.1.y == b.1.y) {
            let dx = width - pad - group.last().unwrap().1.right();
            label_width = label_width.min(dx - 12.0 * s);
            let h = group.iter().map(|(_, r)| r.h).fold(0.0, f32::max);
            for (_, r) in group {
                r.x += dx;
                r.y += ((h - r.h) * 0.5).round();
            }
        }
        let stacked = inner < 420.0 * s || label_width < 220.0 * s;
        if stacked { label_width = inner; }
        let hint_lines = wrap(hint, label_width, &mut measure);
        let hint_height = 16.0 * s * hint_lines.len() as f32;
        let height = if stacked {
            32.0 * s + bottom + 6.0 * s + hint_height + 10.0 * s
        } else {
            (22.0 * s + hint_height).max(bottom) + 24.0 * s
        }.ceil();
        let offset = if stacked { 32.0 * s } else { ((height - bottom) * 0.5).round() };
        for (_, chip) in &mut chips { chip.y += offset; }
        let hint_top = if stacked { offset + bottom + 6.0 * s } else { 34.0 * s };
        Self { label_width, chips, hint_top, id_width: 0.0, hint_lines, height }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct RowLayout {
    pub(super) item_rows: Vec<usize>,
    list: Rect,
    scale: f32,
    pub(super) rows: Vec<Row>,
    height: f32,
    about: Option<Rect>,
}

impl SettingsPage {
    pub(crate) fn invalidate_measurements(&mut self) {
        self.measured = None;
        self.row_layout.get_mut().take();
    }

    pub(crate) fn shortcut_changes(&self, next: &Measurements) -> Option<usize> {
        let old = self.measured.as_ref()?;
        if old.size != next.size || old.atlas != next.atlas || old.font != next.font || old.language != next.language ||
            old.background_failed != next.background_failed || old.info != next.info { return None; }
        for state in [old, next] {
            let action = self.shortcut(*self.shown.get(state.selected)?)?;
            if state.capture.as_ref().is_some_and(|c| c.action != action) { return None; }
        }
        Some(old.selected)
    }

    pub(crate) fn replace_shortcut(&mut self, n: usize, layout: ShortcutLayout) {
        let height = layout.height;
        self.shortcut_rows.insert(self.shown[n], layout);
        let Some(cache) = self.row_layout.get_mut() else { return };
        let Some(&i) = cache.item_rows.get(n) else { return };
        let row = &mut cache.rows[i];
        let delta = height - row.rect.h;
        if delta == 0.0 { return; }
        row.rect.h = height;
        row.control.y = row.rect.y + ((height - row.control.h) / 2.0).round();
        cache.height += delta;
        for row in &mut cache.rows[i + 1..] {
            row.rect.y += delta;
            if matches!(row.kind, RowKind::Item(_)) { row.control.y += delta; }
        }
    }

    pub(crate) fn update_measurements(&mut self, measured: Measurements) {
        self.measured = Some(measured);
        self.row_layout.get_mut().take();
    }
}

impl SettingsGeometry {
    pub(crate) fn present_rows(&mut self, page: &SettingsPage, scroll: f32, now: std::time::Instant, animate: bool) -> bool {
        let offset = self.scroll.round() - scroll.round();
        let shift = page.row_shift.as_ref().filter(|shift| animate && now >= shift.since && !shift.done(now));
        if offset == 0.0 && shift.is_none() { return false; }
        for row in &mut self.rows {
            let slide = match (shift, row.kind) {
                (Some(shift), RowKind::Item(n)) => page.shown.get(n).map_or(0.0, |&item| shift.offset(&page.row_key(item), now)),
                _ => 0.0,
            };
            row.rect.y += offset + slide;
            row.control.y += offset + slide;
        }
        if let Some(about) = &mut self.about { about.y += offset; }
        shift.is_some()
    }
}

pub fn geometry(content: Rect, s: f32, page: &SettingsPage) -> SettingsGeometry {
    page_geometry(content, s, page, None)
}

pub(super) fn page_geometry(content: Rect, s: f32, page: &SettingsPage, viewport: Option<f32>) -> SettingsGeometry {
    let (total, side_w, width) = column_widths(content, s);
    let x0 = (content.x + (content.w - total) / 2.0).round();
    let x = x0 + total - width;
    let top = content.y + (18.0 * s).round();
    let header_h = (40.0 * s).round();
    let field_w = (300.0 * s).min(width * 0.5).round();
    let field = Rect::new(x0 + total - field_w, top, field_w, header_h);
    let clear = Rect::new(field.right() - header_h, top, header_h, header_h).inset(5.0 * s, 5.0 * s);
    let show_filter = PAGES.get(page.page) == Some(&PROFILES) && !page.profiles_advanced;
    let title_end = field.x;
    let title = Rect::new(x0, top, (title_end - x0 - 8.0 * s).max(0.0), header_h);
    let page_menu = (side_w == 0.0 && title.w > 0.0).then_some(title);
    let list_top = field.bottom() + (14.0 * s).round();
    let bottom = content.bottom() - 12.0 * s;
    let restart = (page.restart_pending && bottom >= list_top + 38.0 * s).then(|| {
        let w = (242.0 * s).min(width);
        Rect::new(x + width - w, bottom - 34.0 * s, w, 34.0 * s)
    });
    let profile_tabs = (!page.searching() && PAGES.get(page.page) == Some(&PROFILES)).then(|| {
        let w = (142.0 * s).min((width - 6.0 * s) * 0.5);
        [Rect::new(x, list_top, w, 30.0 * s), Rect::new(x + w + 6.0 * s, list_top, w, 30.0 * s)]
    });
    let scheme_bar = page.colors_page().then(|| SchemeBar::new(Rect::new(x, list_top, width, 0.0), s));
    let list_bottom = restart.map_or(bottom, |r| r.y - 8.0 * s);
    let sample_top = scheme_bar.map_or(list_top, |bar| bar.current.bottom() + (6.0 * s).round());
    let sample_height = (84.0 * s).min((list_bottom - sample_top).max(0.0) * 0.35).round();
    let font_sample = (!page.searching() && matches!(PAGES[page.page.min(PAGES.len() - 1)], APPEARANCE | COLORS) && sample_height > 0.0)
        .then(|| Rect::new(x, sample_top, width, sample_height));
    let rows_top = font_sample.map_or_else(|| profile_tabs.map_or(sample_top, |tabs| tabs[0].bottom() + 4.0 * s), |sample| sample.bottom() + (6.0 * s).round());
    let show_hidden = show_filter.then(|| Rect::new(x, rows_top + 2.0 * s, (200.0 * s).min(width), 32.0 * s));
    let rows_top = show_hidden.map_or(rows_top, |r| r.bottom() + 4.0 * s);
    let list = Rect::new(x, rows_top, width, (list_bottom - rows_top).max(0.0));
    let page_h = (34.0 * s).min((bottom - list_top).max(0.0) / PAGES.len() as f32).floor().max(1.0);
    let pages = if side_w > 0.0 { (0..PAGES.len()).map(|k| Rect::new(x0, list_top + k as f32 * page_h, side_w, page_h - (2.0 * s).round())).collect() } else { Vec::new() };
    let mut slot = page.row_layout.borrow_mut();
    if page.measured.is_none() || slot.as_ref().is_some_and(|layout| layout.list != list || layout.scale != s) { *slot = None; }
    let layout = slot.get_or_insert_with(|| build_rows(page, list, s));
    let height = layout.height;
    let scroll = page.scroll.clamp(0.0, (height - list.h).max(0.0));
    let snapped = scroll.round();
    let mut about = layout.about;
    let mut rows = if let Some(visible) = viewport.filter(|_| about.is_none()) {
        let visible = visible.clamp(0.0, (height - list.h).max(0.0)).round();
        let start = layout.rows.partition_point(|r| r.rect.bottom() < list.y + visible);
        let end = layout.rows.partition_point(|r| r.rect.y <= list.bottom() + visible);
        layout.rows[start..end.max(start)].to_vec()
    } else {
        layout.rows.clone()
    };
    drop(slot);
    if let Some(rect) = &mut about { rect.y -= snapped; }
    for row in &mut rows {
        row.rect.y -= snapped;
        if matches!(row.kind, RowKind::Item(_)) { row.control.y -= snapped; }
    }
    let suggestions = suggestions(page, &rows, list, s);
    SettingsGeometry { page: content, title, page_menu, field, clear, list, rows, pages, suggestions, height, scroll, scheme_bar, font_sample, about, restart, profile_tabs, show_hidden }
}

fn build_rows(page: &SettingsPage, list: Rect, s: f32) -> RowLayout {
    let (x, width) = (list.x, list.w);
    let section_h = (52.0 * s).round();
    let first_section_h = (32.0 * s).round();
    let control_h = (CONTROL_HEIGHT * s).round();
    let mut rows = Vec::new();
    let mut y = list.y;
    let mut section = "";
    let mut about = None;
    let mut first = 0;
    if page.application_page() {
        let gap = (8.0 * s).round();
        let card_h = (56.0 * s).round();
        let about_h = (184.0 * s).round();
        let side_by_side = width >= (530.0 * s).round();
        let about_w = if side_by_side { ((width - gap) * 0.43).round() } else { width };
        let brand = Rect::new(x, y, about_w, about_h);
        about = Some(brand);
        let button_w = (224.0 * s).round().min(about_w - 20.0 * s);
        let button = Rect::new(x + ((about_w - button_w) / 2.0).round(), brand.bottom() - (48.0 * s).round(), button_w, (32.0 * s).round());
        rows.push(Row { kind: RowKind::Item(0), rect: button, control: button });
        let (cards_x, cards_w) = if side_by_side { (brand.right() + gap, width - about_w - gap) } else { (x, width) };
        let mut card_y = if side_by_side { y } else { brand.bottom() + gap };
        for n in 1..APPLICATION_ACTIONS.len() {
            let card = Rect::new(cards_x, card_y, cards_w, card_h);
            rows.push(Row { kind: RowKind::Item(n), rect: card, control: card });
            card_y += card_h + gap;
        }
        first = APPLICATION_ACTIONS.len();
        y = brand.bottom().max(card_y);
    }
    for (n, &i) in page.shown.iter().enumerate().skip(first) {
        #[cfg(test)]
        record_list_work(1, 0);
        let row_section = if about.is_some() {
            APPLICATION_SETTINGS
        } else if SETTINGS.get(i).is_some_and(|s| s.key == "appearance.software-rendering") {
            "Workarounds"
        } else if SETTINGS.get(i).is_some_and(|s| matches!(s.key,"terminal.images" | "terminal.image-file-transfer" | "terminal.images-memory-mb")) {
            "Rendering"
        } else {
            page.section(i)
        };
        if row_section != section {
            section = row_section;
            if section != PROFILES || page.searching() || PAGES.get(page.page) != Some(&PROFILES) {
                let h = if y == list.y { first_section_h } else { section_h };
                rows.push(Row { kind: RowKind::Section(section), rect: Rect::new(x, y, width, h), control: Rect::default() });
                y += h;
            }
        }
        let sync_row = page.sync_row(i);
        let item_h = match page.tree_at(i).map(|r| &r.kind) {
            Some(TreeKind::Profile(_)) => (50.0 * s).round(),
            Some(_) => (38.0 * s).round(),
            None if sync_row.is_some_and(|row| row.stacked(width, s)) => (86.0 * s).round(),
            None => match page.shortcut_rows.get(&i) {
                Some(layout) => layout.height,
                None => card_height(page.name_rows.get(&i).map_or(1, |lines| lines.len().max(1)), page.info_rows.get(&i).or_else(|| page.hint_rows.get(&i)).map_or(1, |lines| lines.len().max(1)), s),
            },
        };
        let rect = Rect::new(x, y, width, item_h);
        let (cw, ch) = match SETTINGS.get(i).map(|s| s.control) {
            Some(Control::Toggle) => (control_size(Control::Toggle, width, s), (20.0 * s).round()),
            Some(c) => (control_size(c, width, s), control_h),
            None if page.scheme_at(i).is_some() => ((300.0 * s).min(width * 0.45).round(), (36.0 * s).round()),
            None => ((CONTROL_WIDTH * s).min(width * 0.45).round(), control_h),
        };
        let control = sync_row.map_or_else(|| Rect::new(rect.right() - cw - (CARD_PAD * s).round(), rect.y + ((item_h - ch) / 2.0).round(), cw, ch), |row| row.control(rect, s));
        rows.push(Row { kind: RowKind::Item(n), rect, control });
        y += item_h;
    }
    let item_rows = rows.iter().enumerate().filter_map(|(i, r)| matches!(r.kind, RowKind::Item(_)).then_some(i)).collect();
    RowLayout { item_rows, list, scale: s, height: y - list.y, rows, about }
}

fn suggestions(page: &SettingsPage, rows: &[Row], list: Rect, s: f32) -> Vec<(usize, Rect)> {
    let (count, index, first) = page.choice_menu.as_ref().map_or((page.font_matches.len(), page.font_index, 0), |menu| (menu.len(), menu.index, menu.first));
    let mut suggestions = Vec::new();
    if count > 0 {
        if let Some(row) = rows.iter().find(|r| r.kind == RowKind::Item(page.selected)) {
            let anchor = row.control;
            if anchor.y >= list.y && anchor.bottom() <= list.bottom() {
                let h = (26.0 * s).round();
                let below = ((list.bottom() - anchor.bottom()) / h) as usize;
                let above = ((anchor.y - list.y) / h) as usize;
                let wanted = count.min(8);
                let flip = below < wanted && above > below;
                let visible = wanted.min(if flip { above } else { below });
                let first = first.min(index).min(count - visible).max((index + 1).saturating_sub(visible));
                let top = if flip { anchor.y - visible as f32 * h } else { anchor.bottom() };
                suggestions.extend((0..visible).map(|i| (first + i, Rect::new(anchor.x, top + i as f32 * h, anchor.w, h))));
            }
        }
    }
    suggestions
}
