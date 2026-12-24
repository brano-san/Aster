use crate::app::{App, Effect, Shared};
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use std::time::Instant;
use aster_vt::search_index::Update;
use crate::config::SearchOptions;
use crate::input::{Key, Mods};
use crate::panes::PaneId;
use aster_gfx::render::Rect;
use aster_vt::search::SearchOptions as VtOptions;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchBar {
    pub pane: PaneId,
    pub query: String,
    pub command: Option<u64>,
    pub error: bool,
    pub missing: bool,
    pub pending: bool,
    pub current: Option<usize>,
    pub count: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchHit {
    Field,
    Case,
    Regex,
    Word,
    Command,
    Older,
    Newer,
    Close,
}

pub struct SearchGeometry {
    pub frame: Rect,
    pub field: Rect,
    pub buttons: [(SearchHit, Rect); 7],
}

pub fn geometry(pane: Rect, s: f32) -> SearchGeometry {
    let margin = (8.0 * s).round().min(pane.w / 8.0).min(pane.h / 8.0);
    let w = (530.0 * s).round().min(pane.w - 2.0 * margin);
    let h = (34.0 * s).round().min(pane.h - 2.0 * margin);
    let frame = Rect::new(pane.right() - w - margin, pane.y + margin, w, h);
    let control_scale = s.min(w / 390.0);
    let b = (26.0 * control_scale).round().min(h);
    let pad = (4.0 * control_scale).round();
    let order = [SearchHit::Close, SearchHit::Newer, SearchHit::Older, SearchHit::Command, SearchHit::Word, SearchHit::Regex, SearchHit::Case];
    let mut buttons = [(SearchHit::Close, Rect::default()); 7];
    let mut x = frame.right() - pad;
    for (i, hit) in order.into_iter().enumerate() {
        let width = if hit == SearchHit::Command { (130.0 * control_scale).round() } else { b };
        x -= width;
        buttons[i] = (hit, Rect::new(x, frame.y + (h - b) / 2.0, width, b));
        x -= if i == 2 { 8.0 * control_scale } else { 2.0 * control_scale };
    }
    let field = Rect::new(frame.x + (10.0 * s).round(), frame.y, (x - frame.x - 14.0 * s).max(0.0), h);
    SearchGeometry { frame, field, buttons }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RulerMark {
    pub rect: Rect,
    pub current: bool,
}

pub(crate) fn ruler_track(pane: Rect, scale: f32) -> Rect {
    let w = (6.0 * scale).round().max(1.0).min(pane.w);
    Rect::new(pane.right() - w, pane.y, w, pane.h)
}

pub(crate) fn ruler_row(track: Rect, y: f32, total: usize) -> Option<usize> {
    if total == 0 || !(track.y..track.bottom()).contains(&y) { return None; }
    Some((((y - track.y) / track.h * total as f32).floor() as usize).min(total - 1))
}

pub(crate) fn ruler_viewport(track: Rect, start: usize, rows: usize, total: usize) -> Rect {
    let stride = track.h / total.max(1) as f32;
    let actual = rows.min(total.saturating_sub(start)) as f32 * stride;
    let height = actual.max(3.0).min(track.h);
    let middle = track.y + start.min(total) as f32 * stride + actual * 0.5;
    let top = (middle - height * 0.5).clamp(track.y, track.bottom() - height);
    Rect::new(track.x, top, track.w, height).snap()
}

pub(crate) fn ruler_marks(track: Rect, rows: &[usize], current: Option<usize>, total: usize) -> Vec<RulerMark> {
    if total == 0 || track.h <= 0.0 { return Vec::new(); }
    let height = track.h.min(2.0);
    let stride = track.h / total as f32;
    let at = current.map_or(rows.len(), |row| rows.partition_point(|&other| other < row));
    let ordered = rows[..at].iter().copied().chain(current).chain(rows[at..].iter().copied());
    let mut marks = Vec::new();
    let mut previous = f32::NEG_INFINITY;
    for row in ordered.take_while(|&row| row < total) {
        let y = (track.y + (row as f32 + 0.5) * stride - height * 0.5).clamp(track.y, track.bottom() - height);
        let is_current = current == Some(row);
        let mark = RulerMark { rect: Rect::new(track.x, y.round().clamp(track.y, track.bottom() - height), track.w, height), current: is_current };
        if y - previous >= 1.0 {
            marks.push(mark);
        } else if is_current {
            if let Some(last) = marks.last_mut() { *last = mark; }
        } else {
            continue;
        }
        previous = y;
    }
    marks
}

#[derive(Default)]
pub(crate) struct Projection {
    key: Option<(u64, Rect, Option<usize>, usize)>,
    pub marks: Vec<RulerMark>,
}

impl Projection {
    pub fn update(&mut self, track: Rect, index: &aster_vt::search::Ruler, current: Option<usize>, total: usize) -> &[RulerMark] {
        let key = (index.version, track, current, total);
        if self.key != Some(key) {
            self.marks = ruler_marks(track, &index.rows, current, total);
            self.key = Some(key);
        }
        &self.marks
    }
}

pub(crate) fn compact_matches(matches: &mut Vec<aster_vt::VisibleMatch>) {
    matches.dedup_by(|next, prior| {
        if next.line != prior.line || prior.end != next.start || prior.current || next.current { return false; }
        prior.end = next.end;
        true
    });
}

pub(crate) fn vt(o: SearchOptions) -> VtOptions {
    VtOptions { regex: o.regex, case_sensitive: o.case_sensitive, whole_word: o.whole_word }
}

enum Navigation {
    Step(bool, Option<usize>),
    Row(usize),
}

#[derive(Default)]
pub(crate) struct PaneSearch {
    deferred: Option<(u64, Navigation)>,
    pub(crate) due: Option<Instant>,
    pub(crate) matches: Vec<aster_vt::VisibleMatch>,
    pub(crate) ruler: Option<aster_vt::search::SearchRuler>,
    pub(crate) projection: Projection,
    id: u64,
    epoch: Option<u64>,
    cancelled: Option<Arc<AtomicBool>>,
    hits: Arc<std::sync::Mutex<crate::archive_search::Hits>>,
    pub(crate) archived: usize,
    selected_archive: Option<usize>,
    reveal: u64,
}

impl PaneSearch {
    pub(crate) fn stale(&self, vt: &mut aster_vt::Terminal) -> bool {
        self.epoch.is_some_and(|epoch| vt.history_coordinates().0 != epoch) || vt.search_status_bounded().is_err()
    }

    pub(crate) fn current(&self, live: Option<usize>) -> Option<usize> {
        self.selected_archive.map(|i| i + 1).or_else(|| live.map(|i| i + self.archived))
    }

    fn cancel_reveal(&mut self) {
        self.selected_archive = None;
        self.reveal = 0;
    }
}

impl Drop for PaneSearch {
    fn drop(&mut self) {
        if let Some(cancelled) = self.cancelled.take() { cancelled.store(true, Ordering::Release); }
    }
}

pub struct Request {
    epoch: u64,
    id: u64,
    archive: Arc<std::sync::Mutex<crate::archive_search::Hits>>,
    query: String,
    options: VtOptions,
    command: Option<u64>,
    terminal: Shared,
    cancelled: Arc<AtomicBool>,
}

impl Request {
    pub fn run(self, mut notify: impl FnMut(u64, Update)) {
        if self.cancelled.load(Ordering::Acquire) { return; }
        let regex = regex::Regex::new(&aster_vt::search::pattern(&self.query, self.options));
        let update = |update| {
            if update == Update::Complete && self.command.is_none() {
                let snapshot = {
                    let mut vt = self.terminal.lock();
                    if vt.history_coordinates().0 != self.epoch { drop(vt); return notify(self.id, Update::Changed); }
                    vt.archive_snapshot()
                };
                match crate::archive_search::Hits::scan_compiled(snapshot, &self.query, self.options, &self.cancelled, regex.as_ref()) {
                    Ok(hits) => *self.archive.lock().unwrap() = hits,
                    Err(error) => self.archive.lock().unwrap().failure = Some(error.to_string()),
                }
            }
            if !self.cancelled.load(Ordering::Acquire) { notify(self.id, update); }
        };
        let Ok(compiled) = &regex else {
            return aster_vt::search_index::run_scoped(&self.terminal, &self.query, self.options, &self.cancelled, self.command, update);
        };
        let search = aster_vt::search_index::LineSearch {
            matches_empty: compiled.is_match(""),
            matcher: &|line, hit| {
                for m in compiled.find_iter(line) {
                    if hit(m.range()).is_break() { break; }
                }
            },
        };
        if search.matches_empty || self.command.is_some() {
            aster_vt::search_index::run_standard_search(&self.terminal, &self.query, self.options, &self.cancelled, self.command, search, update);
        } else {
            aster_vt::search_index::run_with_cancellable_lines(&self.terminal, &self.query, self.options, &self.cancelled, None, search, update);
        }
    }
}

fn selection_crosses_break(vt: &aster_vt::Terminal) -> bool {
    let last = vt.size().rows.saturating_sub(1);
    if last > 0 && vt.selected_columns(0).is_some() && vt.selected_columns(last).is_some() {
        let first = -(vt.display_offset() as i32);
        if vt.buffer_chunk_start(first + last as i32, 1, last as i32) > first { return true; }
    }
    let mut multiline = false;
    vt.selected_cells_at(|entry| multiline |= entry.is_none());
    multiline
}

impl App {
    pub fn open_search(&mut self) {
        let Some(pane) = self.focused_pane() else { return };
        self.reset_shortcut();
        let selected = self.panes.get(&pane).and_then(|p| {
            let vt = p.terminal.lock();
            if !vt.has_selection() || selection_crosses_break(&vt) { return None; }
            if self.config.privacy.mask_secrets == crate::config::MaskSecrets::ScreenAndCopies { self.selection_mask(&vt).text(&vt) }
            else { vt.selection_text() }
        }).filter(|t| !t.contains('\n'));
        let query = selected.or_else(|| self.search.as_ref().map(|s| s.query.clone())).unwrap_or_default();
        self.close_search();
        self.search = Some(SearchBar { pane, query, command: None, error: false, missing: false, pending: false, current: None, count: 0 });
        self.rerun_search();
    }

    pub fn close_search(&mut self) {
        self.pane_search = PaneSearch::default();
        if let Some(bar) = self.search.take() {
            if let Some(p) = self.panes.get(&bar.pane) {
                p.terminal.lock().clear_search();
            }
            if let Some((_, snapshot)) = self.panel_motion.search.content.as_mut() { *snapshot = Some(bar); }
            self.dirty = true;
        }
    }

    pub(crate) fn rerun_search(&mut self) {
        self.pane_search = PaneSearch::default();
        let now = self.clock();
        let Some(bar) = self.search.as_mut() else { return };
        let Some(p) = self.panes.get(&bar.pane) else { return };
        if bar.query.is_empty() { p.terminal.lock().clear_search(); } else { p.terminal.lock().restart_search(); }
        bar.error = false;
        bar.missing = false;
        bar.current = None;
        bar.count = 0;
        bar.pending = !bar.query.is_empty();
        if bar.pending { self.pane_search.due = Some(now + crate::search_sessions::DEBOUNCE); }
        self.dirty = true;
        self.schedule_timer();
    }

    pub(crate) fn request_pane_search(&mut self, now: Instant) {
        if !self.pane_search.due.is_some_and(|due| now >= due) { return; }
        self.pane_search.due = None;
        let Some(bar) = &self.search else { return };
        let Some(terminal) = self.terminal(bar.pane).cloned() else { return };
        let id = crate::search_sessions::next_id();
        let cancelled = Arc::new(AtomicBool::new(false));
        let epoch = terminal.lock().history_coordinates().0;
        self.pane_search.deferred.take_if(|(at, _)| *at != epoch);
        self.pane_search.epoch = Some(epoch);
        let request = Request { id, epoch, archive: self.pane_search.hits.clone(), command: bar.command, query: bar.query.clone(), options: vt(self.config.terminal.search_options), terminal, cancelled: cancelled.clone() };
        self.pane_search.id = id;
        self.pane_search.cancelled = Some(cancelled);
        self.push(Effect::SearchPane(request));
    }

    pub fn pane_search_update(&mut self, id: u64, update: Update) {
        if id != self.pane_search.id { return; }
        if update == Update::Changed { return self.rerun_search(); }
        let Some(bar) = &mut self.search else { return };
        bar.pending = matches!(update, Update::Visible | Update::Progress);
        bar.error = update == Update::Invalid;
        let mut failure = None;
        if update == Update::Complete {
            let mut hits = self.pane_search.hits.lock().unwrap();
            self.pane_search.archived = hits.count;
            failure = hits.failure.take();
        }
        if let Some(pane) = self.panes.get(&bar.pane) {
            let mut terminal = pane.terminal.lock();
            if self.pane_search.stale(&mut terminal) { drop(terminal); return self.rerun_search(); }
            if matches!(update, Update::Visible | Update::Complete) {
                crate::command_blocks::uncover_match(&mut terminal, self.config.terminal.sticky_command);
            }
            let status = terminal.search_status().unwrap_or_default();
            bar.count = status.count + self.pane_search.archived;
            bar.current = self.pane_search.current(status.current);
        }
        bar.missing = !bar.pending && !bar.error && bar.count == 0;
        if update == Update::Complete {
            if let Some((_, navigation)) = self.pane_search.deferred.take() {
                match navigation {
                    Navigation::Row(row) => self.jump_search_row(row),
                    Navigation::Step(older, row) => {
                        if let Some(row) = row { self.jump_search_row(row); }
                        self.search_step(older);
                    }
                }
            }
        }
        if let Some(reason) = failure { self.output_notice(&reason); }
        self.dirty = true;
    }

    fn defer_navigation(&mut self, epoch: u64, navigation: Navigation) {
        let same = self.pane_search.epoch == Some(epoch);
        self.rerun_search();
        if same { self.pane_search.deferred = Some((epoch, navigation)); }
    }

    fn jump_search_row(&mut self, row: usize) {
        let Some(bar) = self.search.as_mut() else { return };
        let Some(pane) = self.panes.get(&bar.pane) else { return };
        let mut vt = pane.terminal.lock();
        if self.pane_search.stale(&mut vt) || !vt.search_jump_to_row(row) { return; }
        self.pane_search.cancel_reveal();
        bar.current = self.pane_search.current(vt.search_status().and_then(|s| s.current));
        crate::command_blocks::uncover_match(&mut vt, self.config.terminal.sticky_command);
    }

    pub fn search_step(&mut self, older: bool) {
        let Some(bar) = self.search.as_mut() else { return };
        if let Some(p) = self.panes.get(&bar.pane) {
            let mut vt = p.terminal.lock();
            if self.pane_search.stale(&mut vt) {
                let epoch = vt.history_coordinates().0;
                let row = self.pane_search.ruler.as_ref().and_then(|r| r.current_row);
                drop(vt);
                return self.defer_navigation(epoch, Navigation::Step(older, row));
            }
            let live = vt.search_status().unwrap_or_default();
            let archived = self.pane_search.archived;
            let total = live.count + archived;
            if archived > 0 {
                let at = self.pane_search.selected_archive.or_else(|| live.current.map(|i| archived + i - 1));
                let next = match (at, older) { (None, true) => total - 1, (None, false) => 0,
                    (Some(i), true) => (i + total - 1) % total, (Some(i), false) => (i + 1) % total };
                if next < archived {
                    drop(vt);
                    let hits = self.pane_search.hits.lock().unwrap();
                    if let Some(line) = hits.line(next) {
                        let request = crate::search_sessions::next_id();
                        self.pane_search.reveal = request;
                        self.pane_search.selected_archive = Some(next);
                        self.effects.push(Effect::ReadArchive { pane: bar.pane, request, line, snapshot: hits.snapshot.clone() });
                        bar.current = Some(next + 1);
                    }
                    self.dirty = true;
                    return;
                }
            }
            let returning = self.pane_search.selected_archive.is_some();
            self.pane_search.cancel_reveal();
            let found = if returning {
                vt.search_jump_to_row(0) && vt.search_step(true) && (older || vt.search_step(false))
            } else {
                vt.search_step(older)
            };
            bar.current = self.pane_search.current(vt.search_status().and_then(|s| s.current));
            if found {
                self.pane_search.ruler = vt.search_ruler();
                crate::command_blocks::uncover_match(&mut vt, self.config.terminal.sticky_command);
            }
            bar.missing = !found && !bar.pending;
        }
        self.dirty = true;
    }

    pub fn archive_line(&mut self, pane: PaneId, request: u64, line: usize, result: std::io::Result<String>) {
        if request == 0 || self.pane_search.reveal != request || self.search.as_ref().is_none_or(|b| b.pane != pane) || self.focused_pane() != Some(pane) { return; }
        if self.terminal(pane).is_none_or(|t| self.pane_search.stale(&mut t.lock())) { return self.rerun_search(); }
        self.pane_search.reveal = 0;
        match result {
            Ok(text) => {
                let title = crate::i18n::tf("Archived history · line {number}", &[("number", &(line + 1).to_string())]);
                self.close_search();
                let id = self.open_view(title, &text, None);
                if let Some(vt) = self.terminal(id) { vt.lock().scroll(aster_vt::Scroll::Top); }
            }
            Err(error) => self.output_notice(&error.to_string()),
        }
    }

    fn toggle(&mut self, hit: SearchHit) {
        if hit == SearchHit::Command {
            let Some(bar) = self.search.as_mut() else { return };
            if bar.command.take().is_none() {
                let cursor = self.copy_mode.filter(|mode| mode.pane == bar.pane);
                bar.command = self.panes.get(&bar.pane).and_then(|p| {
                    let mut vt = p.terminal.lock();
                    let cursor = cursor.map(|mode| mode.point(&mut vt));
                    vt.marked_command_id(cursor)
                });
                if bar.command.is_none() { return self.output_notice(crate::i18n::t("No command marks in this pane")); }
            }
            return self.rerun_search();
        }
        let o = &mut self.config.terminal.search_options;
        match hit {
            SearchHit::Case => o.case_sensitive = !o.case_sensitive,
            SearchHit::Regex => o.regex = !o.regex,
            SearchHit::Word => o.whole_word = !o.whole_word,
            _ => return,
        }
        self.push_save_config();
        self.rerun_search();
    }

    pub(crate) fn search_key(&mut self, key: Key, mods: Mods) -> bool {
        if self.search.is_none() {
            return false;
        }
        match key {
            Key::Escape => self.close_search(),
            Key::Enter | Key::Up if !mods.shift => self.search_step(true),
            Key::Enter | Key::Down => self.search_step(false),
            Key::Up => self.search_step(true),
            Key::Backspace => {
                if let Some(bar) = self.search.as_mut() {
                    if mods.ctrl {
                        crate::text_editor::delete_last_word(&mut bar.query);
                    } else {
                        bar.query.pop();
                    }
                }
                self.rerun_search();
            }
            Key::Char('C') if mods.alt => self.toggle(SearchHit::Case),
            Key::Char('R') if mods.alt => self.toggle(SearchHit::Regex),
            Key::Char('O') if mods.alt => self.toggle(SearchHit::Command),
            Key::Char('W') if mods.alt => self.toggle(SearchHit::Word),
            _ => return false,
        }
        true
    }

    pub(crate) fn search_char(&mut self, c: char) -> bool {
        let Some(bar) = self.search.as_mut() else { return false };
        if !c.is_control() {
            bar.query.push(c);
            self.rerun_search();
        }
        true
    }

    pub(crate) fn search_paste(&mut self, text: &str) -> bool {
        let Some(bar) = self.search.as_mut() else { return false };
        bar.query.push_str(&text.replace(['\r', '\n'], " "));
        self.rerun_search();
        true
    }

    pub(crate) fn search_geometry(&self) -> Option<SearchGeometry> {
        let bar = self.search.as_ref()?;
        let rect = self.layout.panes.iter().find(|(id, _)| *id == bar.pane)?.1;
        Some(geometry(rect, self.ui()))
    }

    pub(crate) fn search_ruler_rect(&self) -> Option<Rect> {
        let bar = self.search.as_ref().filter(|bar| bar.count > 0 && !bar.error)?;
        let pane = self.layout.panes.iter().find(|(id, _)| *id == bar.pane)?.1;
        Some(ruler_track(self.pane_terminal_rect(bar.pane, pane), self.ui()))
    }

    fn search_ruler_click(&mut self, x: f32, y: f32) -> bool {
        let Some(track) = self.search_ruler_rect().filter(|r| r.contains(x, y)) else { return false };
        let Some(pane) = self.search.as_ref().and_then(|bar| self.panes.get(&bar.pane)) else { return false };
        let mut terminal = pane.terminal.lock();
        let Some(row) = ruler_row(track, y, terminal.history() + terminal.size().rows) else { return false };
        if self.pane_search.stale(&mut terminal) {
            let epoch = terminal.history_coordinates().0;
            drop(terminal);
            self.defer_navigation(epoch, Navigation::Row(row));
            return true;
        }
        if !terminal.search_jump_to_row(row) { return false; }
        self.pane_search.ruler = terminal.search_ruler();
        self.pane_search.cancel_reveal();
        crate::command_blocks::uncover_match(&mut terminal, self.config.terminal.sticky_command);
        self.dirty = true;
        true
    }

    pub(crate) fn search_fault_at(&self, x: f32, y: f32) -> bool {
        self.search.as_ref().is_some_and(|bar| bar.error) && self.search_geometry().is_some_and(|geo| geo.field.contains(x, y))
    }

    pub(crate) fn search_click(&mut self, x: f32, y: f32) -> bool {
        let Some(g) = self.search_geometry() else { return false };
        if !g.frame.contains(x, y) {
            return self.search_ruler_click(x, y);
        }
        match g.buttons.iter().find(|(_, r)| r.contains(x, y)).map(|(h, _)| *h) {
            Some(SearchHit::Close) => self.close_search(),
            Some(SearchHit::Older) => self.search_step(true),
            Some(SearchHit::Newer) => self.search_step(false),
            Some(hit) => self.toggle(hit),
            None => {}
        }
        true
    }
}

#[cfg(test)]
#[path = "../test/search.rs"]
mod tests;
