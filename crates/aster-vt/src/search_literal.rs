use crate::search::{SearchOptions, Span};
use crate::search_index::LineMatcher;

pub(crate) fn overlap(query: &str, options: SearchOptions) -> Option<usize> {
    (!options.regex && !options.whole_word && query.is_ascii() && !query.is_empty()).then(|| query.len() - 1)
}

#[derive(Default)]
pub(crate) struct Tail {
    pub start: Option<i64>,
    suffix: String,
    retained: usize,
}

impl Tail {
    pub fn row(&mut self, line: i64, text: &str, wrap: bool, keep: usize, matcher: &LineMatcher, mut hit: impl FnMut(Span)) {
        let cols = text.len();
        self.suffix.push_str(text);
        if wrap {
            self.start.get_or_insert(line);
            if self.suffix.len() < self.retained + (keep+1).max(8192) { return; }
        }
        let length = self.suffix.len();
        let mut next = self.suffix.len().saturating_sub(keep);
        let point = |index: usize| {
            let from_end = length - 1 - index;
            (line - (from_end / cols) as i64, cols - 1 - from_end % cols)
        };
        matcher(&self.suffix,&mut |m| {
            if m.is_empty() || m.end > length { return; }
            hit(Span { start: point(m.start), end: point(m.end - 1) });
            next = next.max(m.end);
        });
        if wrap {
            self.suffix.drain(..next);
            self.retained = self.suffix.len();
        } else {
            self.start = None;
            self.suffix.clear();
            self.retained = 0;
        }
    }
}

#[cfg(test)]
#[path = "../test/search_literal.rs"]
mod tests;
