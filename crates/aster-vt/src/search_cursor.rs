

use crate::buffer_snapshot::BufferVersion;
use crate::search::{compile,Search,SearchOptions,Span};
use crate::search_history::History;
use crate::search_index::Update;
use crate::{Cell,Column,FairMutex,Flags,Line,Point,Terminal};
use std::sync::atomic::{AtomicBool,Ordering};

pub struct Segment<'a> {
    pub start: Point,
    pub cells: &'a [Cell],
    pub wraps: bool,
}

pub struct Cursor<M> {
    matcher: M,
    generation: u64,
    version: BufferVersion,
    first: Point,
    last: Point,
    next: i32,
    previous: Option<Span>,
    finished: bool,
}

impl<M: FnMut(Segment<'_>, &mut dyn FnMut(Span))> Cursor<M> {
    pub fn begin(shared: &FairMutex<Terminal>, query: &str, options: SearchOptions, command: Option<u64>, cancelled: &AtomicBool, matcher: M) -> Result<Option<Self>,String> {
        if cancelled.load(Ordering::Acquire) { return Ok(None); }
        let mut search = Search::for_query(compile(query,options)?,query,options);
        let mut t = shared.lock();
        if cancelled.load(Ordering::Acquire) { return Ok(None); }
        let (top,bottom) = t.buffer_lines();
        let bounds = command.and_then(|id| t.search_command_bounds(id));
        let (first,last) = bounds.unwrap_or_else(|| {
            let from = if command.is_some() { bottom+1 } else { top };
            (Point::new(Line(from),Column(0)),Point::new(Line(bottom),Column(t.size.cols-1)))
        });
        search.command = command;
        search.set_scope(bounds);
        search.building = true;
        search.dirty = false;
        let generation = search.generation;
        t.search = Some(search);
        Ok(Some(Self { matcher,generation,version:t.buffer_version(),first,last,next:first.line.0,previous:None,finished:false }))
    }

    fn current(&self, t: &Terminal) -> bool {
        t.buffer_version() == self.version && t.search.as_ref().is_some_and(|s| s.building && s.generation == self.generation)
    }

    pub fn advance(&mut self, shared: &FairMutex<Terminal>, cancelled: &AtomicBool) -> Option<Update> {
        if self.finished || cancelled.load(Ordering::Acquire) { return None; }
        let (rows,cols) = {
            let t = shared.lock();
            if !self.current(&t) { return Some(Update::Changed); }
            let count = (8192/t.size.cols).clamp(1,128) as i32;
            let through = (self.next+count-1).min(self.last.line.0);
            let rows: Vec<_> = (self.next..=through).map(|row| t.term.grid()[Line(row)].clone()).collect();
            (rows,t.size.cols)
        };
        let mut history = History::default();
        let mut screen = Vec::new();
        for row in rows {
            if cancelled.load(Ordering::Acquire) { return None; }
            let line = Line(self.next);
            let start = if line == self.first.line { self.first.column.0.min(cols) } else { 0 };
            let end = if line == self.last.line { (self.last.column.0+1).min(cols) } else { cols };
            let wraps = line < self.last.line && row[Column(cols-1)].flags.contains(Flags::WRAPLINE);
            let part = Segment { start:Point::new(line,Column(start)),cells:&row[..][start.min(end)..end],wraps };
            (self.matcher)(part,&mut |span| {
                if span.start > span.end || span.start.1 >= cols || span.end.1 >= cols
                    || span.start < (i64::from(self.first.line.0),self.first.column.0)
                    || span.end >= (i64::from(line.0),end)
                    || self.previous.is_some_and(|prev| prev.end >= span.start) { return; }
                if span.end.0 < 0 { history.push(span,cols); } else { screen.push(span); }
                self.previous = Some(span);
            });
            self.next += 1;
        }
        let mut t = shared.lock();
        if cancelled.load(Ordering::Acquire) { return None; }
        if !self.current(&t) { return Some(Update::Changed); }
        let search = t.search.as_mut().unwrap();
        search.add_chunk(history,screen,i64::from(self.next)-1,false);
        self.finished = self.next > self.last.line.0;
        if self.finished {
            search.finish_build(0);
            if search.current_point().is_none() { t.search_step(true); }
        }
        t.bump();
        Some(if self.finished { Update::Complete } else { Update::Progress })
    }
}

#[cfg(test)]
#[path = "../test/search_cursor.rs"]
mod tests;
