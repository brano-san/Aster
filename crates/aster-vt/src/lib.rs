mod indexed_colors;
mod inspection;
mod rewind;
pub mod archive;
pub mod bitmap;
pub mod sixel;
mod graphics;
mod image_file;
pub use image_file::ImageFileTransfer;
mod image_decoder;
mod image_animation;
mod graphemes;
mod image_placeholder;
pub use image_placeholder::CHARACTER as IMAGE_PLACEHOLDER;
mod graphics_stream;
pub mod multiplexer;
pub mod matched_lines;
mod command_handler;
mod repeat_cycle;
mod utf8_boundary;
mod sync_output;
pub use sync_output::SyncDeadline;
mod color_queries;
mod capabilities;
mod command_marks;
pub mod buffer_text;
pub mod buffer_snapshot;
pub mod protected_output;
mod protected_cells;
pub mod fixture;
mod osc;
mod program_notifications;
mod output_text;
mod output_progress;
mod palette;
mod selection_motion;
pub mod selection_search;
pub mod schemes;
pub mod search;
mod search_history;
mod search_literal;
mod search_matches;
mod search_wrapped;
pub mod search_index;
pub mod search_cursor;

pub use alacritty_terminal::grid::Scroll;
pub use alacritty_terminal::index::{Column, Line, Point, Side};
pub use alacritty_terminal::selection::SelectionType;
pub use alacritty_terminal::sync::FairMutex;
pub use alacritty_terminal::term::cell::{Cell, Flags};
pub use alacritty_terminal::term::TermMode;
pub use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor, Rgb};
pub use command_marks::{CommandBlock, CommandSummary, CommandTiming, CompletedCommand, SavedTail, StickyCommand};
pub use osc::{ProgramState, Progress, ProgressState};
pub use palette::{luminance, Palette};
pub use search::{SearchOverview, SearchStatus, VisibleMatch};

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::selection::{Selection, SelectionRange};
use alacritty_terminal::term::cell::LineLength;
use alacritty_terminal::term::{Config, Osc52, Term};
use alacritty_terminal::vte::ansi::CursorStyle;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NotificationReports {
    pub activation: bool,
    pub close: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VtEvent {
    Write(Vec<u8>),
    Title(String),
    ResetTitle,
    Bell,
    Notify { title: String, body: String, id: String, report: NotificationReports },
    CloseNotification(String),
    ProgramWaiting(String),
    Clipboard(String),
    ClipboardRead { selection: u8, bell: bool },
    CommandRecorded(Box<CompletedCommand>),
    Control(multiplexer::Event),
    CommandStarted { output_seq: u64 },
    CommandFinished { code: Option<i32>, output_seq: u64 },
}

pub type Sink = Arc<dyn Fn(VtEvent) + Send + Sync>;

pub fn character_width(c: char) -> usize {
    unicode_width::UnicodeWidthChar::width(c).unwrap_or(0)
}

#[derive(Clone)]
pub struct Listener {
    sink: Sink,
    cell: Arc<AtomicU32>,
    replaying: Arc<AtomicBool>,
    colors: Arc<std::sync::RwLock<color_queries::QueryColors>>,
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let ev = match event {
            Event::PtyWrite(s) => VtEvent::Write(s.into_bytes()),
            Event::Title(t) => VtEvent::Title(t),
            Event::ResetTitle => VtEvent::ResetTitle,
            Event::Bell => VtEvent::Bell,
            Event::ClipboardStore(_, text) => VtEvent::Clipboard(text),
            Event::ColorRequest(index, format) => {
                if self.replaying.load(Ordering::Relaxed) { return; }
                let Some(color) = self.colors.read().unwrap().get(index) else { return };
                VtEvent::Write(format(color).into_bytes())
            }
            _ => return,
        };
        if !self.replaying.load(Ordering::Relaxed) || matches!(ev, VtEvent::Title(_) | VtEvent::ResetTitle) {
            (self.sink)(ev);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Size {
    pub cols: usize,
    pub rows: usize,
}

impl Size {
    pub fn new(cols: usize, rows: usize) -> Self {
        Self { cols: cols.max(2), rows: rows.max(1) }
    }
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Options {
    pub scrollback: usize,
    #[serde(with = "fixture::Shape")]
    pub cursor: CursorShape,
    pub blink: bool,
    pub word_separators: String,
}

impl Default for Options {
    fn default() -> Self {
        Self { scrollback: 25_000, cursor: CursorShape::Block, blink: true, word_separators: " ()[]{}'\"".into() }
    }
}

pub type OutputObserver = Box<dyn FnMut(&[u8]) -> bool + Send + Sync>;

pub struct Terminal {
    history_coordinates: (u64, i64),
    term: Term<Listener>,
    untouched: bool,
    resolved_selection: std::cell::Cell<Option<(u64, Option<SelectionRange>)>>,
    parser: utf8_boundary::WholeCharProcessor,
    sync_watched: bool,
    sync_work: usize,
    pending_clear: Option<bool>,
    size: Size,
    cell: Arc<AtomicU32>,
    title: Option<String>,
    seq: u64,
    output_seq: u64,
    publications: u64,
    new_output: bool,
    transport_repaints: bool,
    progress: output_progress::OutputProgress,
    detect_progress: bool,
    clusters: graphemes::Clusters,
    explicit_state: Option<ProgramState>,
    progress_working: bool,
    envelope: osc::Envelope,
    sniffer: osc::Sniffer,
    notifications: program_notifications::Notifications,
    marks: command_marks::Marks,
    batch: sync_output::Batch,
    keyboard: command_handler::KeyboardStacks,
    scroll_region: std::ops::Range<i32>,
    cwd: Option<String>,
    cwd_reported: bool,
    cwd_host: String,
    user_vars: std::collections::BTreeMap<String, String>,
    context_generation: u64,
    search: Option<search::Search>,
    search_candidates: Option<search_index::Candidates>,
    selection_from_buffer_match: bool,
    options: Options,
    listener: Listener,
    recording: Option<fixture::Recording>,
    announcements: Option<std::collections::VecDeque<char>>,
    output_observer: Option<OutputObserver>,
    inspection: Option<Box<inspection::Inspection>>,
    rewind: rewind::Ring,
    archive: archive::Archive,
    graphics: graphics::Graphics,
    pub graphics_file: Option<graphics::FileReader>,
    pub image_file_transfer: ImageFileTransfer,
    image_shell: Option<image_file::Shell>,
    row_generations: Vec<u64>,
    graphics_stream: graphics_stream::Stream,
    image_decode: graphics::DecodeMode,
    pub multiplexer_integration: bool,
    matched_lines: Option<Box<matched_lines::Monitor>>,
    grid_mask: protected_cells::GridMask,
    protected_output: Option<Box<protected_output::ProtectedOutput>>,
}

pub struct VisibleCell<'a> {
    pub line: usize,
    pub col: usize,
    pub cell: &'a Cell,
    pub selected: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cursor {
    pub line: usize,
    pub col: usize,
    #[serde(with = "fixture::Shape")]
    pub shape: CursorShape,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wide: bool,
}

#[derive(Clone, Copy)]
pub struct FrameSelection {
    range: Option<SelectionRange>,
    offset: usize,
    cols: usize,
}

fn inverted(range: &SelectionRange) -> bool { range.is_block && range.start.column > range.end.column }

pub(crate) fn selected_range(selection: &Selection, term: &Term<Listener>) -> Option<SelectionRange> {
    selection.to_range(term).filter(|range| !inverted(range))
}

impl FrameSelection {
    pub fn columns(&self, line: usize) -> Option<(usize, usize)> {
        let selection = self.range?;
        let row = line as i32 - self.offset as i32;
        if inverted(&selection) || !(selection.start.line.0..=selection.end.line.0).contains(&row) { return None; }
        Some((if selection.is_block || row == selection.start.line.0 { selection.start.column.0 } else { 0 },
            if selection.is_block || row == selection.end.line.0 { selection.end.column.0 } else { self.cols - 1 }))
    }
}

#[cfg(test)]
std::thread_local!(static RESOLVED_SELECTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

impl Terminal {
    pub fn new(size: Size, options: Options, sink: Sink) -> Self {
        let size = Size::new(size.cols, size.rows);
        let cell = Arc::new(AtomicU32::new(0));
        let listener = Listener { sink, cell: cell.clone(), replaying: Arc::default(), colors: Arc::default() };
        Self { history_coordinates: (0, 0), term: Term::new(config(&options), &size, listener.clone()), untouched: true, resolved_selection: Default::default(), parser: Default::default(), sync_watched: false, sync_work: 0, pending_clear: None, size, cell, title: None, seq: 0, output_seq: 0, publications: 0, new_output: false, transport_repaints: false, progress: Default::default(), detect_progress: true, clusters: Default::default(), explicit_state: None, progress_working: false, envelope: Default::default(), sniffer: osc::Sniffer::default(), notifications: Default::default(), marks: command_marks::Marks::default(), batch: Default::default(), keyboard: Default::default(), scroll_region: 0..size.rows as i32, cwd: None, cwd_reported: false, cwd_host: String::new(), user_vars: Default::default(), context_generation: 0, search: None, search_candidates: None, selection_from_buffer_match: false, options, listener, recording: None, rewind: Default::default(), archive: Default::default(), graphics: Default::default(), graphics_file: None, image_file_transfer: Default::default(), image_shell: None, row_generations: Vec::new(), graphics_stream: Default::default(), image_decode: Default::default(), multiplexer_integration: true, announcements: None, output_observer: None, inspection: None, matched_lines: None, grid_mask: Default::default(), protected_output: None }
    }

    fn copy_input_policy(&self, fresh: &mut Self) {
        fresh.clusters.forced = self.clusters.forced;
        fresh.set_detect_progress(self.detect_progress);
    }

    pub fn blank_for_replay(&self, size: Size) -> Self {
        let mut fresh = Self::new(size, self.options.clone(), self.listener.sink.clone());
        fresh.set_palette(self.listener.colors.read().unwrap().palette);
        fresh.graphics.cap = self.graphics.cap;
        self.copy_input_policy(&mut fresh);
        fresh.multiplexer_integration = self.multiplexer_integration;
        fresh.image_file_transfer = self.image_file_transfer;
        fresh.cell.store(self.cell.load(Ordering::Relaxed), Ordering::Relaxed);
        fresh.cwd.clone_from(&self.cwd);
        fresh.cwd_reported = self.cwd_reported;
        fresh.cwd_host.clone_from(&self.cwd_host);
        fresh.user_vars.clone_from(&self.user_vars);
        fresh.context_generation = self.context_generation;
        if self.recording.is_some() { fresh.enable_fixture_recording(); }
        fresh
    }

    pub fn feed_replay(&mut self, bytes: &[u8]) {
        self.feed_replay_inner(bytes, false);
    }

    fn feed_replay_inner(&mut self, bytes: &[u8], saved: bool) {
        self.listener.replaying.store(true, Ordering::Relaxed);
        self.feed_inner(bytes, saved);
        self.listener.replaying.store(false, Ordering::Relaxed);
    }

    pub fn replace_with_replay(&mut self, mut fresh: Self) {
        fresh.resize(self.size);
        {
            let current = self.listener.colors.read().unwrap();
            let mut colors = fresh.listener.colors.write().unwrap();
            colors.palette = current.palette;
            colors.subscribed = current.subscribed;
        }
        if fresh.options != self.options { fresh.set_options(self.options.clone()); }
        fresh.term.is_focused = self.term.is_focused;
        fresh.cell.store(self.cell.load(Ordering::Relaxed), Ordering::Relaxed);
        fresh.title.clone_from(&self.title);
        fresh.marks.record_commands = self.marks.record_commands;
        fresh.seq = self.seq.wrapping_add(1);
        fresh.output_seq = self.output_seq.wrapping_add(1);
        fresh.transport_repaints = self.transport_repaints;
        fresh.graphics_file = self.graphics_file;
        fresh.image_file_transfer = self.image_file_transfer;
        fresh.image_shell = self.image_shell.take();
        self.copy_input_policy(&mut fresh);
        fresh.archive = std::mem::take(&mut self.archive);
        fresh.protected_output = self.protected_output.take();
        fresh.inspection = self.inspection.take();
        fresh.matched_lines = self.matched_lines.take();
        if let Some(monitor) = &mut fresh.matched_lines { monitor.screen_changed(); }
        fresh.search = self.search.take();
        if let Some(found) = fresh.search.as_mut() { found.reset_index(); }
        fresh.history_coordinates = (self.history_coordinates.0.wrapping_add(1), 0);
        *self = fresh;
        if self.graphics_stream.in_control_mode() { (self.listener.sink)(VtEvent::Control(multiplexer::Event::Enter)); }
    }

    pub fn next_session(&mut self, options: Options, sink: Sink, cwd: Option<String>) -> Self {
        if let Some(recording) = &mut self.recording {
            recording.push(fixture::Step::NewSession { options: options.clone() });
        }
        if self.mode().contains(TermMode::ALT_SCREEN) {
            self.term.swap_alt();
            self.marks.leave_alt(&mut self.term);
        }
        let mut fresh = Self::new(self.size, options, sink);
        self.copy_input_policy(&mut fresh);
        fresh.set_palette(self.listener.colors.read().unwrap().palette);
        fresh.term.is_focused = self.term.is_focused;
        fresh.cell.store(self.cell.load(Ordering::Relaxed), Ordering::Relaxed);
        let grid = self.term.grid_mut();
        let point = grid.cursor.point;
        grid.cursor = Default::default();
        grid.cursor.point = point;
        grid.saved_cursor = grid.cursor.clone();
        std::mem::swap(fresh.term.grid_mut(), grid);
        fresh.untouched = false;
        self.archive.shrink(&mut fresh.term, fresh.options.scrollback, self.protected_output.as_deref());
        fresh.term.grid_mut().update_history(fresh.options.scrollback);
        fresh.multiplexer_integration = self.multiplexer_integration;
        fresh.image_file_transfer = self.image_file_transfer;
        fresh.graphics = std::mem::take(&mut self.graphics);
        fresh.graphics.invalidate_decode();
        fresh.graphics.clear(true);
        fresh.graphics.partial = None;
        fresh.graphics.retain_history(fresh.history());
        fresh.marks = self.marks.new_session();
        fresh.recording = self.recording.take();
        fresh.marks.retain_history(fresh.history(), fresh.size.rows);
        fresh.cwd = cwd;
        fresh.seq = self.seq.wrapping_add(1);
        fresh.output_seq = self.output_seq;
        fresh.history_coordinates = (self.history_coordinates.0.wrapping_add(1), 0);
        fresh.archive = std::mem::take(&mut self.archive);
        fresh.protected_output = self.protected_output.take();
        fresh.inspection = self.inspection.take();
        fresh.matched_lines = self.matched_lines.take();
        if let Some(monitor) = &mut fresh.matched_lines { monitor.screen_changed(); }
        fresh.search = self.search.take();
        if let Some(found) = fresh.search.as_mut() {
            found.reset_index();
        }
        fresh
    }

    fn refresh_command_scope(&mut self) {
        if let Some(id) = self.search.as_ref().and_then(|s| s.command) {
            let bounds = self.search_command_bounds(id);
            if let Some(search) = &mut self.search { search.set_scope(bounds); }
        }
    }

    pub fn set_search(&mut self, query: &str, options: search::SearchOptions) -> Result<(), String> {
        self.search = None;
        self.bump();
        if query.is_empty() {
            return Ok(());
        }
        let mut found = search::Search::for_query(search::compile(query, options)?, query, options);
        found.refresh(&self.term);
        self.search = Some(found);
        Ok(())
    }

    pub fn clear_search(&mut self) {
        self.search_candidates = None;
        self.restart_search();
    }

    pub fn restart_search(&mut self) {
        self.search = None;
        self.bump();
    }

    pub fn search_step(&mut self, older: bool) -> bool {
        self.refresh_command_scope();
        let Some(found) = self.search.as_mut() else { return false };
        found.refresh(&self.term);
        let Some(point) = found.step(older) else { return false };
        self.term.scroll_to_point(point);
        self.record_fixture_view();
        self.bump();
        true
    }

    pub fn search_status_bounded(&mut self) -> Result<Option<SearchStatus>,u64> {
        self.refresh_command_scope();
        let Some(found) = self.search.as_mut() else { return Ok(None) };
        if found.over_budget(&self.term) { return Err(found.generation); }
        found.refresh(&self.term);
        Ok(Some(found.status()))
    }

    pub fn search_status(&mut self) -> Option<SearchStatus> {
        self.refresh_command_scope();
        let found = self.search.as_mut()?;
        found.refresh(&self.term);
        Some(found.status())
    }

    pub fn visible_matches(&mut self) -> Vec<VisibleMatch> {
        let mut out = Vec::new();
        self.visible_matches_into(&mut out);
        out
    }

    pub fn visible_matches_into(&mut self, out: &mut Vec<VisibleMatch>) {
        out.clear();
        self.refresh_command_scope();
        let Some(found) = self.search.as_mut() else { return };
        found.refresh(&self.term);
        found.visible_into(self.term.grid().display_offset(), self.size.rows, self.size.cols,out);
    }

    pub fn search_ruler(&mut self) -> Option<search::SearchRuler> {
        self.refresh_command_scope();
        let found = self.search.as_mut()?;
        found.refresh(&self.term);
        let grid = self.term.grid();
        Some(found.ruler(grid.history_size(),grid.display_offset(),self.size.rows))
    }

    pub fn search_overview(&mut self) -> Option<SearchOverview> {
        self.refresh_command_scope();
        let found = self.search.as_mut()?;
        found.refresh(&self.term);
        let grid = self.term.grid();
        Some(found.overview(grid.history_size(), grid.display_offset(), self.size.rows))
    }

    pub fn search_jump_to_row(&mut self, row: usize) -> bool {
        self.refresh_command_scope();
        let Some(found) = self.search.as_mut() else { return false };
        found.refresh(&self.term);
        let grid = self.term.grid();
        let history = grid.history_size();
        let row = row.min(history + self.size.rows - 1);
        if !found.select_nearest(row, history) { return false; }
        let viewport_start = row.saturating_sub(self.size.rows / 2).min(history);
        let offset = history - viewport_start;
        self.term.scroll_display(Scroll::Delta(offset as i32 - grid.display_offset() as i32));
        self.record_fixture_view();
        self.bump();
        true
    }

    pub fn search_marks(&mut self) -> Vec<(f32, bool)> {
        self.refresh_command_scope();
        let Some(found) = self.search.as_mut() else { return Vec::new() };
        found.refresh(&self.term);
        found.marks(self.term.grid().history_size(), self.size.rows)
    }

    pub fn cwd(&self) -> Option<&str> {
        self.cwd.as_deref()
    }

    pub fn set_cwd(&mut self, cwd: Option<String>) {
        self.context_generation = self.context_generation.wrapping_add(1);
        self.cwd_host.clear();
        self.cwd = cwd;
        self.cwd_reported = false;
    }

    pub fn cwd_host(&self) -> &str { &self.cwd_host }

    pub fn user_vars(&self) -> &std::collections::BTreeMap<String, String> { &self.user_vars }

    pub fn context_generation(&self) -> u64 { self.context_generation }

    pub fn reported_cwd(&self) -> Option<&str> {
        if self.cwd_reported { self.cwd() } else { None }
    }

    pub fn line_text(&self, line: usize) -> (String, Vec<usize>) {
        self.row_text(self.viewport_point(line, 0).line.0)
    }

    pub fn buffer_lines(&self) -> (i32, i32) {
        (self.term.topmost_line().0, self.term.bottommost_line().0)
    }

    pub fn history_coordinates(&mut self) -> (u64, i64) {
        self.history_coordinates
    }

    pub fn reveal_line(&mut self, line: i32) {
        let rows = self.size.rows as i32;
        let offset = self.display_offset() as i32;
        let viewport = line + offset;
        let target = if viewport < 0 { -line } else if viewport >= rows { rows - 1 - line } else { offset };
        let target = target.clamp(0, self.history() as i32);
        if target != offset {
            self.scroll(Scroll::Delta(target - offset));
        }
    }

    pub fn row_text(&self, line: i32) -> (String, Vec<usize>) {
        let mut text = String::with_capacity(self.size.cols);
        let mut cols = Vec::with_capacity(self.size.cols);
        let (top, bottom) = self.buffer_lines();
        let row = &self.term.grid()[Line(line.clamp(top, bottom))];
        for col in 0..self.size.cols {
            let cell = &row[Column(col)];
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            text.push(cell.c);
            cols.push(col);
            for &c in cell.zerowidth().unwrap_or_default() {
                text.push(c);
                cols.push(col);
            }
        }
        (text, cols)
    }

    pub fn options(&self) -> &Options {
        &self.options
    }

    pub fn set_options(&mut self, options: Options) {
        if self.options == options {
            return;
        }
        if let Some(recording) = &mut self.recording {
            recording.push(fixture::Step::Options { options: options.clone() });
        }
        if options.scrollback < self.options.scrollback {
            self.search_candidates = None;
            if let Some(found) = &mut self.search { found.reset_index(); }
            if self.archive.enabled() {
                self.with_primary(|t| t.archive.shrink(&mut t.term, options.scrollback, t.protected_output.as_deref()));
            }
        }
        self.term.set_options(config(&options));
        let primary_history = if self.mode().contains(TermMode::ALT_SCREEN) { options.scrollback } else { self.history() };
        self.marks.retain_history(primary_history, self.size.rows);
        self.graphics.retain_history(primary_history);
        self.options = options;
        self.bump();
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.feed_inner(bytes, false);
    }

    pub fn diagnostic_tail(&self) -> Vec<u8> { self.protected_output.as_ref().map_or_else(Vec::new, |p| p.final_tail()) }

    pub fn diagnostic_text(&self, text: &str) -> String {
        self.protected_output.as_ref().map_or_else(|| text.to_owned(), |p| p.clean_text(text))
    }

    pub fn private_input(&self) -> bool { self.protected_output.as_ref().is_some_and(|p| p.awaiting_echo()) }

    pub fn protect_input(&mut self, bytes: &[u8]) {
        self.grid_mask.reset();
        self.protected_output.get_or_insert_with(Default::default).begin_echo(bytes);
    }

    pub fn feed_session_output<'a>(&mut self, bytes: &'a [u8]) -> std::borrow::Cow<'a, [u8]> {
        self.feed_inner(bytes, false)
    }

    fn feed_inner<'a>(&mut self, bytes: &'a [u8], saved: bool) -> std::borrow::Cow<'a, [u8]> {
        self.feed_timed(bytes,saved,std::time::Instant::now)
    }

    fn feed_timed<'a>(&mut self, bytes: &'a [u8], saved: bool, clock: impl Fn() -> std::time::Instant) -> std::borrow::Cow<'a, [u8]> {
        if self.pending_clear.is_some() || !self.graphics_stream.replaying && !self.listener.replaying.load(Ordering::Relaxed) && self.sync_deadline().is_some_and(|at| at <= clock()) {
            self.finish_sync();
        }
        self.search_candidates = None;
        self.new_output = self.display_offset() > 0 && (self.new_output || !bytes.is_empty() && !saved);
        if self.mode().contains(TermMode::ALT_SCREEN) { self.sample_rewind(clock()); }
        let mut masks = Vec::new();
        let old = self.protected_output.as_ref().map_or(0,|p| p.pending_len());
        let diagnostic = match &mut self.protected_output {
            Some(filter) => filter.filter_inner(bytes,std::time::Instant::now(),Some(&mut masks)),
            None => std::borrow::Cow::Borrowed(bytes),
        };
        if !saved && self.output_observer.as_mut().is_some_and(|observer| observer(&diagnostic)) { self.output_observer = None; }
        if let Some(recording) = &mut self.recording { recording.output(&diagnostic, saved); }
        if let Some(trace) = &mut self.inspection { trace.output(&diagnostic); }
        if let Some(search) = &mut self.search { search.dirty = true; }
        let output_seq = self.output_seq.wrapping_add(1);
        self.marks.begin_input_chunk();
        self.parse_filtered(bytes,saved,output_seq,old,masks);
        self.finish_observation();
        self.output_seq = output_seq;
        self.bump();
        if self.mode().contains(TermMode::ALT_SCREEN) { self.sample_rewind(clock()); }
        diagnostic
    }

    fn finish_observation(&mut self) {
        if let Some(monitor) = &mut self.matched_lines {
            monitor.observe(&self.term,&mut self.marks,self.protected_output.as_deref(),false,None);
            monitor.invalidate();
        }
        self.marks.extend_input(&self.term);
    }

    fn parse_output(&mut self, bytes: &[u8], saved: bool, output_seq: u64, private: bool) {
        self.untouched = false;
        let replaying = self.listener.replaying.load(Ordering::Relaxed);
        if self.graphics_stream.replaying && !replaying {
            self.listener.replaying.store(true, Ordering::Relaxed);
            self.publish_batch(true, output_seq);
            self.listener.replaying.store(false, Ordering::Relaxed);
            self.parser = Default::default();
            self.sniffer = Default::default();
            self.envelope = Default::default();
            self.graphics_stream.finish_replay();
            self.graphics.partial = None;
        }
        self.graphics_stream.replaying = replaying;
        let mut stream = std::mem::take(&mut self.graphics_stream);
        stream.feed(bytes, self.graphics.cap > 0, self.multiplexer_integration, |part| match part {
            graphics_stream::Part::Start(kind,data,reserved) => {
                if let Some((_,partial)) = &mut self.graphics.partial {
                    if kind == graphics_stream::Kind::Apc { *data = std::mem::take(partial); }
                    else { partial.shrink_to_fit(); *reserved = partial.capacity(); }
                }
            }
            graphics_stream::Part::CancelApc => self.graphics.partial = None,
            graphics_stream::Part::Text(text) => self.parse_text_private(text,saved,output_seq,private),
            graphics_stream::Part::Image(kind,prefix,data) => self.receive_image(kind,prefix,data,saved,output_seq),
            graphics_stream::Part::Query(kind) => self.ordered_image(graphics::Command::Query(kind), saved, output_seq),
            graphics_stream::Part::Control(event) => if !saved && !self.listener.replaying.load(Ordering::Relaxed) { (self.listener.sink)(VtEvent::Control(event)); },
        });
        self.graphics_stream = stream;
    }

    fn parse_text_private(&mut self, bytes: &[u8], saved: bool, output_seq: u64, private: bool) {
        let mut envelope = std::mem::take(&mut self.envelope);
        envelope.feed(bytes, private, |part, protected| self.ordered_text(part, saved, output_seq, protected));
        self.envelope = envelope;
    }

    fn dispatch_text(&mut self, bytes: &[u8], saved: bool, output_seq: u64, private: bool) {
        self.dispatch(bytes, saved, output_seq, private, None);
    }

    fn dispatch(&mut self, bytes: &[u8], saved: bool, output_seq: u64, private: bool, motion: Option<(usize, usize)>) {
        let cwd = &mut self.cwd;
        let cwd_reported = &mut self.cwd_reported;
        let notify = !self.listener.replaying.load(Ordering::Relaxed);
        let mut handler = command_handler::HandlerWithMarks {
            clusters: &mut self.clusters, progress: &mut self.progress, detect_progress: self.detect_progress && notify && !saved && !private,
            grid_mask: &mut self.grid_mask, private, search: self.search.as_mut(), term: &mut self.term, graphics: &mut self.graphics, archive: &mut self.archive, scrollback: self.options.scrollback, view: 0, repeat: 0, skip: 0, cycle: None, rewind: &mut self.rewind, marks: &mut self.marks, region: &mut self.scroll_region,
            history_coordinates: &mut self.history_coordinates, listener: &self.listener, output_seq, announcements: self.announcements.as_mut().filter(|_| notify), keyboard: &mut self.keyboard, inspection: self.inspection.as_deref_mut(), matched: self.matched_lines.as_deref_mut().filter(|_| notify), protected: self.protected_output.as_deref(),
        };
        if let Some((lines, column)) = motion {
            use alacritty_terminal::vte::ansi::Handler;
            for _ in 0..lines { handler.linefeed(); }
            handler.goto_col(column);
            return;
        }
        let work = &mut self.sync_work;
        let size = self.size;
        let mut advance = |parser: &mut utf8_boundary::WholeCharProcessor, handler: &mut command_handler::HandlerWithMarks<'_>, bytes: &[u8], added: usize| {
            if parser.sync_timeout().sync_timeout().is_none() { *work = 0; }
            let buffered = parser.sync_bytes_count() + bytes.len();
            parser.advance(handler, bytes);
            if parser.sync_bytes_count() + 3 < buffered { *work = 0; }
            if parser.sync_timeout().sync_timeout().is_some() {
                let held = &bytes[bytes.len().saturating_sub(parser.sync_bytes_count())..];
                *work = work.saturating_add(added + osc::text_work(held, size, handler.term.mode().contains(TermMode::INSERT)));
                if *work >= osc::WORK_BATCH { parser.stop_sync(handler); }
            }
        };
        let parser = &mut self.parser;
        let mut consumed = 0;
        self.sniffer.scan(bytes, |end, sequence| {
            let payload = match sequence {
                osc::Sequence::Osc(payload) => payload,
                osc::Sequence::Rows(_) | osc::Sequence::Modes => {
                    advance(parser, &mut handler, &bytes[consumed..end], sequence.held_work(size, false));
                    consumed = end;
                    return;
                }
                osc::Sequence::Repeat(count) => {
                    if count <= command_handler::repeat_limit(handler.term.columns(), handler.term.screen_lines()) {
                        advance(parser, &mut handler, &bytes[consumed..end], count);
                        consumed = end;
                    } else {
                        advance(parser, &mut handler, &bytes[consumed..end - 1], 0);
                        if parser.sync_timeout().sync_timeout().is_some() { parser.stop_sync(&mut handler); }
                        handler.repeat = count;
                        parser.advance(&mut handler, &bytes[end - 1..end]);
                        handler.repeat = 0;
                        handler.cycle = None;
                        consumed = end;
                    }
                    return;
                }
                osc::Sequence::Version | osc::Sequence::Capabilities(_) => {
                    advance(parser, &mut handler, &bytes[consumed..end], 0);
                    consumed = end;
                    if notify && !saved {
                        let bytes = match sequence {
                            osc::Sequence::Capabilities(names) => capabilities::answers(names),
                            _ => concat!("\x1bP>|Aster ", env!("CARGO_PKG_VERSION"), "\x1b\\").as_bytes().to_vec(),
                        };
                        (handler.listener.sink)(VtEvent::Write(bytes));
                    }
                    return;
                }
                osc::Sequence::SchemeQuery => {
                    advance(parser, &mut handler, &bytes[consumed..end], 0);
                    consumed = end;
                    if notify && !saved { handler.listener.report_scheme(); }
                    return;
                }
            };
            if notify && !saved && !private {
                if let Some(ev) = self.notifications.parse(payload) { (handler.listener.sink)(ev); }
            }
            if handler.inspection.is_some() {
                advance(parser, &mut handler, &bytes[consumed..end], 0);
                consumed = end;
                if let Some(trace) = &mut handler.inspection { trace.osc(payload, handler.protected); }
            }
            if let Some(dir) = osc::cwd(payload) {
                let host = payload.strip_prefix(b"7;file://").and_then(|uri| uri.split(|&b| b == b'/').next())
                    .and_then(|host| std::str::from_utf8(host).ok()).unwrap_or_default();
                let changed = cwd.as_deref() != Some(dir.as_ref());
                if changed || self.cwd_host != host {
                    self.context_generation = self.context_generation.wrapping_add(1);
                    host.clone_into(&mut self.cwd_host);
                }
                if changed { *cwd = Some(dir.into_owned()); }
                *cwd_reported = true;
            }
            if !private && !saved {
                if let Some((key, value)) = osc::user_var(payload) {
                    if (self.user_vars.len() < 64 || self.user_vars.contains_key(key)) && self.user_vars.get(key) != Some(&value) {
                        self.user_vars.insert(key.to_owned(), value);
                        self.context_generation = self.context_generation.wrapping_add(1);
                    }
                }
            }
            if let Some(state) = osc::progress(payload) {
                advance(parser, &mut handler, &bytes[consumed..end], 0);
                consumed = end;
                handler.progress.explicit(state, std::time::Instant::now(), parser.sync_timeout().sync_timeout().is_some());
                self.progress_working = state.is_some_and(|p| p.state == ProgressState::Indeterminate);
            }
            if !private {
                if let Some((state, body)) = osc::program_status(payload) {
                    if notify && !saved && state == Some(ProgramState::Waiting) && self.explicit_state != state {
                        (handler.listener.sink)(VtEvent::ProgramWaiting(program_notifications::text(body)));
                    }
                    self.explicit_state = state;
                    self.progress_working = false;
                }
            }
            if let Some(mark) = osc::command_mark(payload, saved) {
                advance(parser, &mut handler, &bytes[consumed..end], 0);
                consumed = end;
                if matches!(mark, osc::CommandMark::Prompt { .. }) { self.explicit_state = None; }
                if matches!(mark, osc::CommandMark::Prompt { .. } | osc::CommandMark::Done(_)) {
                    *handler.progress = Default::default();
                    self.progress_working = false;
                }
                if parser.sync_timeout().sync_timeout().is_some() { parser.stop_sync(&mut handler); }
                handler.command_mark(mark, notify, cwd.as_deref());
            }
        });
        advance(parser, &mut handler, &bytes[consumed..], 0);
        if (bytes.is_empty() || private) && parser.sync_timeout().sync_timeout().is_some() { parser.stop_sync(&mut handler); }
        handler.progress.finish_chunk(handler.term);
        if handler.matched.as_ref().is_some_and(|m| m.coalesce) {
            if let Some(monitor) = handler.matched { monitor.deferred = monitor.dirty; }
        } else { handler.observe_line(false); }

    }

    fn bump(&mut self) {
        if self.new_output && self.display_offset() == 0 { self.new_output = false; }
        self.seq = self.seq.wrapping_add(1);
    }

    pub fn seq(&self) -> u64 {
        self.seq
    }

    pub fn announce_lines(&mut self, enabled: bool) { self.announcements = enabled.then(Default::default); }

    pub fn has_announcement(&self) -> bool { self.announcements.as_ref().is_some_and(|q| !q.is_empty()) }

    pub fn take_announcement(&mut self) -> String { self.announcements.as_mut().map_or_else(String::new, |q| q.drain(..).collect()) }

    pub fn set_output_observer(&mut self, observer: Option<OutputObserver>) { self.output_observer = observer.map(output_text::observe); }

    pub fn prompt_serial(&self) -> u64 { self.marks.prompt_serial }

    pub fn output_seq(&self) -> u64 {
        self.output_seq
    }

    pub fn progress(&self) -> Option<Progress> {
        self.progress.value()
    }

    pub fn force_graphemes(&mut self, enabled: bool) {
        if self.clusters.forced == enabled { return; }
        if let Some(recording) = &mut self.recording { recording.force_graphemes(enabled); }
        self.clusters.forced = enabled;
    }

    pub fn set_detect_progress(&mut self, enabled: bool) {
        self.detect_progress = enabled;
        if !enabled { self.progress.clear_detected(); }
    }

    pub fn progress_deadline(&self) -> Option<std::time::Instant> { self.progress.deadline() }
    pub fn expire_progress(&mut self, now: std::time::Instant) -> bool { self.progress.expire(now) }

    pub fn program_state(&self) -> Option<ProgramState> {
        self.explicit_state.or(self.progress_working.then_some(ProgramState::Working))
    }

    pub fn acknowledge_done(&mut self) {
        if self.explicit_state == Some(ProgramState::Done) { self.explicit_state = None; }
    }

    pub fn size(&self) -> Size {
        self.size
    }

    pub fn resize(&mut self, size: Size) {
        self.resize_inner(size, false);
    }

    pub fn set_transport_repaints(&mut self, repaints: bool) {
        self.transport_repaints = repaints;
    }

    pub fn transport_repaints(&self) -> bool {
        self.transport_repaints
    }

    pub fn resize_session(&mut self, size: Size) {
        self.resize_inner(size, !self.transport_repaints);
    }

    fn resize_inner(&mut self, size: Size, redraw_prompt: bool) {
        let size = Size::new(size.cols, size.rows);
        self.search_candidates = None;
        if size != self.size {
            self.batch.discard_images();
            self.graphics.invalidate_decode();
            self.clusters.last = None;
            self.history_coordinates.0 = self.history_coordinates.0.wrapping_add(1);
            if let Some(trace) = &mut self.inspection { trace.event(format!("resize {} × {}", size.cols, size.rows)); }
            if let Some(recording) = &mut self.recording {
                recording.push(fixture::Step::Resize { size, redraw_prompt });
            }
            if self.untouched && self.term.selection.is_none() {
                self.rebuild_empty(size);
            } else {
                self.resize_contents(size, redraw_prompt);
            }
            self.scroll_region = 0..size.rows as i32;
            if let Some(found) = self.search.as_mut() { found.reset_index(); }
            self.bump();
        }
    }

    fn rebuild_empty(&mut self, size: Size) {
        let focused = self.term.is_focused;
        self.term = Term::new(config(&self.options), &size, self.listener.clone());
        self.term.is_focused = focused;
        self.size = size;
    }

    fn resize_contents(&mut self, size: Size, redraw_prompt: bool) {
        if redraw_prompt { self.marks.clear_prompt_before_resize(&mut self.term); }
        let alt = self.mode().contains(TermMode::ALT_SCREEN);
        let selection = self.term.selection.take_if(|_| alt && size.cols == self.size.cols);
        let scrolled = if alt { (self.term.grid().cursor.point.line.0 + 1 - size.rows as i32).max(0) } else { 0 };
        let rows = Line(0)..Line(self.size.rows as i32);
        self.graphics.shift(true, 0..rows.end.0, -scrolled, 0);
        self.with_primary(|t| t.resize_grid(size));
        if let Some(selection) = selection { self.term.selection = selection.rotate(&self.term, &rows, scrolled); }
    }

    fn resize_grid(&mut self, size: Size) {
        let archive_resize = self.archive.enabled();
        if archive_resize {
            let bound = (self.history() + self.size.rows).saturating_mul(self.size.cols.div_ceil(size.cols) + 1);
            self.term.grid_mut().update_history(bound.max(self.options.scrollback));
        }
        let hidden = self.graphics.anchor_resize(&mut self.marks, self.term.history_size());
        let reflowed = size.cols != self.size.cols;
        self.size = size;
        self.marks.resize(&mut self.term, size, self.selection_from_buffer_match);
        if reflowed {
            let grid = self.term.grid_mut();
            grid.cursor.input_needs_wrap &= grid.cursor.point.column.0 + 1 == size.cols;
            command_marks::normalize_grid(grid);
        }
        if archive_resize {
            self.archive.shrink(&mut self.term, self.options.scrollback, self.protected_output.as_deref());
            self.term.grid_mut().update_history(self.options.scrollback);
            self.marks.retain_history(self.history(), size.rows);
        }
        self.graphics.finish_resize(&mut self.marks,size.rows,&hidden);
    }

    pub fn set_cell_pixels(&mut self, w: u16, h: u16) {
        self.cell.store(u32::from(w) << 16 | u32::from(h), Ordering::Relaxed);
    }

    pub fn mode(&self) -> TermMode {
        *self.term.mode()
    }

    pub fn set_focus(&mut self, focused: bool) {
        self.term.is_focused = focused;
    }

    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    pub fn set_title(&mut self, title: Option<String>) {
        self.title = title;
    }

    pub fn display_offset(&self) -> usize {
        self.term.grid().display_offset()
    }

    pub fn history(&self) -> usize {
        self.term.grid().history_size()
    }

    pub fn has_new_output(&self) -> bool {
        self.new_output && self.display_offset() > 0 && !self.mode().contains(TermMode::ALT_SCREEN)
    }

    pub fn scroll(&mut self, scroll: Scroll) {
        self.marks.stop_navigation();
        let before = self.display_offset();
        self.term.scroll_display(scroll);
        if before != self.display_offset() { self.record_fixture_view(); }
        self.bump();
    }

    pub fn colors(&self) -> &alacritty_terminal::term::color::Colors {
        self.term.colors()
    }

    pub fn cursor(&self) -> Cursor {
        self.frame_cursor_selection().0
    }

    pub fn frame_cursor_selection(&self) -> (Cursor, FrameSelection) {
        let mut p = self.term.grid().cursor.point;
        if self.term.grid()[p].flags.contains(Flags::WIDE_CHAR_SPACER) { p.column -= 1; }
        let line = p.line.0 + self.display_offset() as i32;
        let visible = self.mode().contains(TermMode::SHOW_CURSOR) && (0..self.size.rows as i32).contains(&line);
        let shape = if visible { self.term.cursor_style().shape } else { CursorShape::Hidden };
        let wide = self.term.grid()[p].flags.contains(Flags::WIDE_CHAR);
        let cursor = Cursor { line: line.max(0) as usize, col: p.column.0, shape, wide };
        (cursor, self.frame_selection())
    }

    fn frame_selection(&self) -> FrameSelection {
        let range = self.resolved_selection.get().filter(|(seq, _)| *seq == self.seq).map_or_else(|| {
            let range = self.term.selection.as_ref().and_then(|selection| {
                #[cfg(test)]
                RESOLVED_SELECTIONS.set(RESOLVED_SELECTIONS.get() + 1);
                selection.to_range(&self.term)
            });
            self.resolved_selection.set(Some((self.seq, range)));
            range
        }, |(_, range)| range);
        FrameSelection { range, offset: self.display_offset(), cols: self.size.cols }
    }

    pub fn row_generations(&mut self) -> &[u64] {
        use alacritty_terminal::term::TermDamage;
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let fresh = NEXT.fetch_add(1,Ordering::Relaxed);
        self.row_generations.resize(self.size.rows,fresh);
        match self.term.damage() {
            TermDamage::Full => self.row_generations.fill(fresh),
            TermDamage::Partial(lines) => for line in lines { if let Some(slot) = self.row_generations.get_mut(line.line) { *slot = fresh; } },
        }
        self.term.reset_damage();
        &self.row_generations
    }

    pub fn selected_columns(&self, line: usize) -> Option<(usize,usize)> {
        self.frame_selection().columns(line)
    }

    pub fn visible_row(&self, line: usize, f: impl FnMut(VisibleCell<'_>)) {
        self.visible_row_with_selection(line, self.selected_columns(line), f);
    }

    pub fn visible_row_with_selection(&self, line: usize, columns: Option<(usize, usize)>, mut f: impl FnMut(VisibleCell<'_>)) {
        let row = Line(line as i32 - self.display_offset() as i32);
        let cells = &self.term.grid()[row];
        for col in 0..self.size.cols {
            let column = Column(col);
            let selected = columns.is_some_and(|(start, end)| start <= col && col <= end);
            f(VisibleCell { line,col,cell: &cells[column],selected });
        }
    }

    pub fn blank_cell(&self, row: usize, column: usize) -> bool {
        if row >= self.size.rows || column >= self.size.cols { return false; }
        let cell = &self.term.grid()[self.viewport_point(row, column)];
        cell.c == ' ' && cell.zerowidth().is_none() && !cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
    }

    pub fn visible(&self, mut f: impl FnMut(VisibleCell<'_>)) {
        let content = self.term.renderable_content();
        let offset = content.display_offset as i32;
        let selection = content.selection;
        for item in content.display_iter {
            let line = item.point.line.0 + offset;
            if line < 0 {
                continue;
            }
            let selected = selection.is_some_and(|s| s.contains(item.point));
            f(VisibleCell { line: line as usize, col: item.point.column.0, cell: item.cell, selected });
        }
    }

    pub fn viewport_point(&self, line: usize, col: usize) -> Point {
        let line = line.min(self.size.rows - 1) as i32 - self.display_offset() as i32;
        Point::new(Line(line), Column(col.min(self.size.cols - 1)))
    }

    pub fn start_selection(&mut self, ty: SelectionType, point: Point, side: Side) {
        self.selection_from_buffer_match = false;
        self.term.selection = Some(Selection::new(ty, point, side));
        self.bump();
    }

    pub fn update_selection(&mut self, point: Point, side: Side) {
        self.selection_from_buffer_match = false;
        if let Some(s) = self.term.selection.as_mut() {
            s.update(point, side);
            self.bump();
        }
    }

    pub fn select_cells_to(&mut self, point: Point) {
        self.selection_from_buffer_match = false;
        if let Some(selection) = self.term.selection.as_mut() {
            selection.update(point, Side::Right);
            selection.include_all();
            self.bump();
        }
    }

    pub fn select_all(&mut self) {
        self.selection_from_buffer_match = false;
        let mut s = Selection::new(SelectionType::Simple, Point::new(self.term.topmost_line(), Column(0)), Side::Left);
        s.update(Point::new(self.term.bottommost_line(), Column(self.size.cols - 1)), Side::Right);
        self.term.selection = Some(s);
        self.bump();
    }

    pub fn clear_selection(&mut self) {
        self.selection_from_buffer_match = false;
        if self.term.selection.take().is_some() {
            self.bump();
        }
    }

    pub fn has_selection(&self) -> bool {
        self.term.selection.as_ref().is_some_and(|s| !s.is_empty())
    }

    pub fn selection_text(&self) -> Option<String> {
        let selection = self.term.selection.as_ref()?;
        let SelectionRange { start, end, is_block } = selected_range(selection, &self.term)?;
        let mut text = if is_block {
            let rows: Vec<_> = (start.line.0..=end.line.0).map(Line).map(|line| {
                let row = self.text_between(Point::new(line, start.column), Point::new(line, end.column), line == end.line || start.column.0 != 0);
                row.trim_end().to_owned()
            }).collect();
            rows.join("\n")
        } else {
            self.text_between(start, end, true)
        };
        if selection.ty == SelectionType::Lines { text.push('\n'); }
        Some(text).filter(|s| !s.is_empty())
    }

    fn wrapped_wide(&self, line: Line) -> Option<(Point, &Cell)> {
        if line >= self.term.bottommost_line() || !self.term.grid()[line][self.term.last_column()].flags.contains(Flags::LEADING_WIDE_CHAR_SPACER) { return None; }
        let point = Point::new(line + 1i32, Column(0));
        Some((point, &self.term.grid()[point])).filter(|(_, cell)| cell.flags.contains(Flags::WIDE_CHAR))
    }

    pub(crate) fn text_between(&self, start: Point, mut end: Point, wrapped: bool) -> String {
        if end.column < self.term.last_column() || !self.term.grid()[end].flags.contains(Flags::LEADING_WIDE_CHAR_SPACER) {
            return self.term.bounds_to_string(start, end);
        }
        let mut text = String::new();
        if start < end {
            end.column -= 1;
            text = self.term.bounds_to_string(start, end);
        }
        if let Some((_, cell)) = self.wrapped_wide(end.line).filter(|_| wrapped) {
            text.push(cell.c);
            text.extend(cell.zerowidth().into_iter().flatten());
        }
        text
    }

    pub fn buffer_text(&self) -> String {
        self.text_between(Point::new(self.term.topmost_line(), Column(0)), Point::new(self.term.bottommost_line(), self.term.last_column()), false)
    }

    pub fn selected_cells(&self, mut visit: impl FnMut(Option<&Cell>)) {
        self.selected_cells_at(|entry| visit(entry.map(|(_, cell)| cell)));
    }

    pub fn selected_cells_at(&self, mut visit: impl FnMut(Option<(Point, &Cell)>)) {
        let Some(selection) = &self.term.selection else { return };
        let Some(range) = selected_range(selection, &self.term) else { return };
        let last = self.term.last_column();
        for line in (range.start.line.0..=range.end.line.0).map(Line) {
            let row = &self.term.grid()[line];
            let mut start = if range.is_block || line == range.start.line { range.start.column.0 } else { 0 };
            let end = if range.is_block || line == range.end.line { range.end.column } else { last };
            if row[Column(start)].flags.contains(Flags::WIDE_CHAR_SPACER) {
                start = start.saturating_sub(1);
            }
            let occupied = row.line_length().0.min(end.0 + 1);
            let mut cells = &row[..][start.min(occupied)..occupied];
            if range.is_block {
                let used = cells.iter().rposition(|c| !c.c.is_whitespace() || c.zerowidth().is_some()).map_or(0, |i| i + 1);
                cells = &cells[..used];
            }
            for (offset, cell) in cells.iter().enumerate() {
                if !cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    visit(Some((Point::new(line, Column(start + offset)), cell)));
                }
            }
            if end == last && (line == range.end.line || range.is_block && range.start.column.0 != 0) {
                if let Some(entry) = self.wrapped_wide(line) { visit(Some(entry)); }
            }
            if line != range.end.line && (range.is_block || !row[last].flags.contains(Flags::WRAPLINE)) {
                visit(None);
            }
        }
        if selection.ty == SelectionType::Lines {
            visit(None);
        }
    }

    pub fn clear_display(&mut self, keep_prompt: bool) {
        if self.sync_deadline().is_some() && !self.graphics_stream.replaying {
            self.pending_clear = Some(keep_prompt && self.pending_clear.unwrap_or(true));
            return;
        }
        self.clear_grid(keep_prompt);
    }

    fn clear_grid(&mut self, keep_prompt: bool) {
        self.clear_selection();
        self.scroll(Scroll::Bottom);
        if let Some(recording) = &mut self.recording { recording.push(fixture::Step::ClearDisplay { keep_prompt }); }
        let alt = self.mode().contains(TermMode::ALT_SCREEN);
        let rows = self.size.rows as i32;
        let grid = self.term.grid_mut();
        let (first, kept) = if keep_prompt && !alt {
            let mut first = grid.cursor.point.line.0;
            let mut last = first;
            let end = Column(self.size.cols - 1);
            while first > 0 && grid[Line(first - 1)][end].flags.contains(Flags::WRAPLINE) { first -= 1; }
            while last + 1 < rows && grid[Line(last)][end].flags.contains(Flags::WRAPLINE) { last += 1; }
            if first > 0 {
                grid.scroll_up(&(Line(0)..Line(rows)), first as usize);
                grid.cursor.point.line -= first;
                self.history_coordinates.1 += i64::from(first);
                self.marks.shift(0..rows, -first, 0, rows);
            }
            (first, last - first + 1)
        } else {
            grid.cursor.point = Point::new(Line(0), Column(0));
            grid.cursor.input_needs_wrap = false;
            (0, 0)
        };
        if kept < rows {
            grid.reset_region(Line(kept)..);
            if !alt { self.marks.shift(kept..rows, rows, 0, rows); }
        }
        self.graphics.keep_rows(alt, first..first + kept);
        self.grid_mask.keep_rows(alt, first..first + kept);
        self.clusters.last = None;
        if let Some(monitor) = &mut self.matched_lines { monitor.screen_changed(); }
        self.reset_history();
    }

    pub fn clear_history(&mut self) {
        if let Some(recording) = &mut self.recording { recording.push(fixture::Step::ClearHistory); }
        self.reset_history();
    }

    fn reset_history(&mut self) {
        self.search_candidates = None;
        self.row_generations.clear();
        self.history_coordinates.0 = self.history_coordinates.0.wrapping_add(1);
        self.term.grid_mut().clear_history();
        if !self.mode().contains(TermMode::ALT_SCREEN) {
            self.archive.clear();
            self.marks.retain_history(0, self.size.rows);
            self.graphics.retain_history(0);
        }
        if let Some(found) = self.search.as_mut() {
            found.reset_index();
        }
        self.bump();
    }

    pub fn prompt_line(&self) -> (String, usize) {
        let grid = self.term.grid();
        let point = grid.cursor.point;
        let row = &grid[point.line];
        let text: String = (0..point.column.0.min(self.size.cols)).map(|c| row[Column(c)].c).collect();
        (text, grid.history_size() + point.line.0.max(0) as usize)
    }

    pub fn tail_lines(&self, max: usize) -> Vec<String> {
        let top = self.term.topmost_line().0;
        let grid = self.term.grid();
        let wrapped = |line: i32| grid[Line(line)][Column(self.size.cols - 1)].flags.contains(Flags::WRAPLINE);
        let mut lines: Vec<String> = Vec::new();
        let mut text = String::new();
        let mut end = self.term.bottommost_line().0;
        while lines.len() < max && end >= top {
            let mut start = end;
            while start > top && wrapped(start - 1) {
                start -= 1;
            }
            text.clear();
            for line in start..=end {
                let from = text.len();
                for cell in &grid[Line(line)][..] { command_marks::append_cell(&mut text, cell); }
                if !wrapped(line) {
                    let kept = text[from..].trim_end().len();
                    text.truncate(from + kept);
                }
            }
            if !text.is_empty() || !lines.is_empty() {
                lines.push(text.as_str().to_owned());
            }
            end = start - 1;
        }
        lines.reverse();
        lines
    }

    pub fn screen_text(&self) -> String {
        let mut rows = vec![String::new(); self.size.rows];
        self.visible(|v| {
            if !v.cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                if let Some(row) = rows.get_mut(v.line) {
                    row.push(v.cell.c);
                }
            }
        });
        let mut out: Vec<&str> = rows.iter().map(|r| r.trim_end()).collect();
        while out.last().is_some_and(|r| r.is_empty()) {
            out.pop();
        }
        out.join("\n")
    }

    pub fn debug_dump(&self) -> String {
        use std::fmt::Write;
        let p = self.term.grid().cursor.point;
        let mut dump = format!("Grid: {}x{}\nCursor (row, column; 1-based): {}, {}\nModes: {:?}\nScrollback:\n",
            self.size.cols, self.size.rows, p.line.0 + 1, p.column.0 + 1, self.mode());
        let row = |line| {
            let mut s = String::new();
            for cell in &self.term.grid()[Line(line)][..] {
                if !cell.flags.contains(Flags::WIDE_CHAR_SPACER) && !protected_output::masked(cell, &mut s) { s.push(cell.c); }
            }
            s.truncate(s.trim_end().len());
            s
        };
        for line in self.term.topmost_line().0.max(-DUMP_HISTORY)..0 {
            writeln!(dump, "{}", row(line)).unwrap();
        }
        self.image_dump(&mut dump);
        dump.push_str("Screen:\n");
        let screen = (0..self.size.rows).map(|i| row(self.viewport_point(i, 0).line.0)).collect::<Vec<_>>().join("\n");
        dump.push_str(screen.trim_end_matches('\n'));
        self.diagnostic_text(&dump)
    }
}

pub const DUMP_HISTORY: i32 = 200;

fn config(options: &Options) -> Config {
    Config {
        kitty_keyboard: true,
        scrolling_history: options.scrollback,
        default_cursor_style: CursorStyle { shape: options.cursor, blinking: options.blink },
        semantic_escape_chars: options.word_separators.clone(),
        osc52: Osc52::OnlyCopy,
        ..Config::default()
    }
}

#[cfg(test)]
#[path = "../test/terminal.rs"]
mod tests;

#[cfg(test)]
#[path = "../test/search_stream.rs"]
mod search_stream;

#[cfg(test)]
#[path = "../test/fixture.rs"]
mod fixture_tests;

#[cfg(test)]
#[path = "../test/random.rs"]
mod random;

#[cfg(test)]
#[path = "../test/randomised.rs"]
mod randomised;

#[cfg(test)]
#[path = "../test/model.rs"]
mod model;

#[cfg(test)]
#[path = "../test/model_regressions.rs"]
mod model_regressions;
