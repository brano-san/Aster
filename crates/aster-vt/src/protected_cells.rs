use crate::{Column,Line,Listener,Point,Terminal,TermMode};
use crate::protected_output::PRIVATE;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::term::{Term,cell::CellExtra};
use std::ops::Range;
use std::sync::Arc;

struct Pending {
    byte: usize,
    row: i64,
    column: Column,
    alt: bool,
    stamp: Arc<CellExtra>,
    empty: bool,
}

#[derive(Default)]
pub(crate) struct GridMask {
    cells: Vec<Pending>,
    pub byte: Option<usize>,
    scroll: i64,
}

impl GridMask {
    pub fn reset(&mut self) { *self = Self::default(); }

    pub fn keep_rows(&mut self, alt: bool, rows: Range<i32>) {
        self.cells.retain_mut(|p| {
            if p.alt != alt { return true; }
            if !(i64::from(rows.start)..i64::from(rows.end)).contains(&(p.row - self.scroll)) { return false; }
            p.row -= i64::from(rows.start);
            true
        });
    }

    pub fn shifted(&mut self, delta: i32) {
        if self.byte.is_some() { self.scroll -= i64::from(delta); }
    }

    pub fn mark(&mut self, term: &mut Term<Listener>, point: Point) {
        let Some(byte) = self.byte else { return };
        let alt = term.mode().contains(TermMode::ALT_SCREEN);
        let cell = &mut term.grid_mut()[point];
        let empty = cell.extra.is_none();
        let stamp = Arc::new(cell.extra.as_deref().cloned().unwrap_or_default());
        cell.extra = Some(stamp.clone());
        self.cells.push(Pending { byte,row:i64::from(point.line.0)+self.scroll,column:point.column,alt,stamp,empty });
    }

    fn resolve(&mut self, term: &mut Term<Listener>, start: usize, masks: &[Range<usize>]) {
        let alt = term.mode().contains(TermMode::ALT_SCREEN);
        self.cells.retain_mut(|p| {
            if p.byte >= start { p.byte -= start; return true; }
            let line = p.row-self.scroll;
            if p.alt == alt && line >= i64::from(term.topmost_line().0) && line <= i64::from(term.bottommost_line().0) && p.column.0 < term.columns() {
                let cell = &mut term.grid_mut()[Line(line as i32)][p.column];
                if cell.extra.as_ref().is_some_and(|e| Arc::ptr_eq(e,&p.stamp)) {
                    if !masks.first().is_some_and(|range| range.contains(&p.byte)) { cell.flags.remove(PRIVATE); }
                    if p.empty { cell.extra = None; }
                }
            }
            false
        });
        if self.cells.is_empty() { self.reset(); }
    }
}

impl Terminal {
    pub(crate) fn parse_filtered(&mut self, bytes: &[u8], saved: bool, seq: u64, old: usize, masks: Vec<Range<usize>>) {
        let Some(filter) = self.protected_output.as_ref() else { return self.parse_output(bytes,saved,seq,false) };
        let pending = filter.pending_len();
        let start = old+bytes.len()-pending;
        self.grid_mask.resolve(&mut self.term,start,&masks);
        let mut next = filter.withheld;
        if next > 0 { self.parse_secret(&bytes[..next],saved,seq); }
        for range in masks {
            let from = range.start.saturating_sub(old).max(next);
            let end = range.end.saturating_sub(old);
            if next < from { self.parse_output(&bytes[next..from],saved,seq,false); }
            if end > from { self.parse_secret(&bytes[from..end],saved,seq); }
            next = next.max(end);
        }
        let clear = start.saturating_sub(old);
        if next < clear { self.parse_output(&bytes[next..clear],saved,seq,false); }
        if pending != 0 {
            for (i,byte) in bytes[clear..].iter().enumerate() {
                self.grid_mask.byte = Some(old+clear+i-start);
                self.parse_secret(std::slice::from_ref(byte),saved,seq);
            }
            self.grid_mask.byte = None;
        }
        self.protected_output.as_mut().unwrap().finish_titles(self.envelope.active() || self.envelope.escape_pending() || self.graphics_stream.osc_prefix()!=0);
    }

    fn parse_secret(&mut self, bytes: &[u8], saved: bool, seq: u64) {
        let inspection = self.inspection.take();
        self.parse_output(bytes,saved,seq,true);
        self.inspection = inspection;
    }
}
