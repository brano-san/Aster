use std::ops::Range;

const HIT: i32 = 16;
const RUN: i32 = 24;
const WORD: i32 = 20;
const FIRST: i32 = 12;
const GAP: i32 = 1;
const LEAD: i32 = 1;
const MAX_LEN: usize = 1024;
const NONE: i32 = i32::MIN / 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    pub score: i32,
    pub ranges: Vec<Range<usize>>,
}

fn word_start(prev: Option<char>, c: char) -> bool {
    match prev {
        None => true,
        Some(p) => !p.is_alphanumeric() || (p.is_lowercase() && c.is_uppercase()) || (p.is_alphabetic() != c.is_alphabetic()),
    }
}

pub(crate) fn fold(c: char) -> char {
    match c {
        'A'..='Z' => c.to_ascii_lowercase(),
        '\0'..='\u{7f}' | 'а'..='я' => c,
        'ё' | 'Ё' => 'е',
        'А'..='Я' => char::from_u32(c as u32 + 0x20).unwrap_or(c),
        _ => c.to_lowercase().next().unwrap_or(c),
    }
}

fn query_chars(query: &str) -> impl Iterator<Item = char> + '_ {
    query.chars().filter(|c| !c.is_whitespace()).map(fold)
}

fn subsequence(query: &str, text: &str) -> bool {
    fits(query_chars(query), text)
}

fn fits(mut wanted: impl Iterator<Item = char>, text: &str) -> bool {
    let Some(mut next) = wanted.next() else { return true };
    for c in text.chars().take(MAX_LEN) {
        if fold(c) == next {
            match wanted.next() {
                Some(c) => next = c,
                None => return true,
            }
        }
    }
    false
}

#[derive(Default)]
struct Scratch {
    cells: Vec<(usize, usize, char, i32)>,
    previous: Vec<i32>,
    current: Vec<i32>,
    parents: Vec<u16>,
}

#[derive(Clone, Debug, Default)]
pub struct Query(Vec<char>);

impl Query {
    pub fn new(query: &str) -> Self {
        Self(query_chars(query).take(MAX_LEN + 1).collect())
    }

    pub(crate) fn reset(&mut self, query: &str) {
        self.0.clear();
        self.0.extend(query_chars(query).take(MAX_LEN + 1));
    }

    pub fn score(&self, text: &str) -> Option<i32> {
        self.run::<false>(text, Vec::new).map(|m| m.score)
    }

    pub(crate) fn highlight(&self, text: &str, ranges: impl FnOnce() -> Vec<Range<usize>>) -> Option<Match> {
        self.run::<true>(text, ranges)
    }

    fn run<const RANGES: bool>(&self, text: &str, ranges: impl FnOnce() -> Vec<Range<usize>>) -> Option<Match> {
        if !fits(self.0.iter().copied(), text) { return None; }
        let prefix = &text.as_bytes()[..text.len().min(MAX_LEN)];
        let text = if let Some(&last) = self.0.last().filter(|_| prefix.is_ascii()) {
            let end = prefix.iter().rposition(|b| char::from(b.to_ascii_lowercase()) == last)?;
            &text[..=end]
        } else { text };
        SCRATCH.with(|slot| match slot.try_borrow_mut() {
            Ok(mut scratch) => evaluate::<RANGES>(&self.0, text, &mut scratch, ranges()),
            Err(_) => evaluate::<RANGES>(&self.0, text, &mut Scratch::default(), ranges()),
        })
    }
}

thread_local! {
    static SCRATCH: std::cell::RefCell<Scratch> = std::cell::RefCell::new(Scratch::default());
    static QUERY: std::cell::RefCell<Vec<char>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub fn fuzzy(query: &str, text: &str) -> Option<Match> {
    if !subsequence(query, text) { return None; }
    QUERY.with(|slot| {
        let Ok(mut letters) = slot.try_borrow_mut() else { return Query::new(query).highlight(text, Vec::new) };
        letters.clear();
        letters.extend(query_chars(query));
        SCRATCH.with(|slot| match slot.try_borrow_mut() {
            Ok(mut scratch) => evaluate::<true>(&letters, text, &mut scratch, Vec::new()),
            Err(_) => evaluate::<true>(&letters, text, &mut Scratch::default(), Vec::new()),
        })
    })
}

fn evaluate<const RANGES: bool>(q: &[char], text: &str, scratch: &mut Scratch, mut ranges: Vec<Range<usize>>) -> Option<Match> {
    if q.is_empty() { return Some(Match { score: 0, ranges: Vec::new() }); }
    let Scratch { cells, previous, current, parents } = scratch;
    let mut prev_char = None;
    cells.clear();
    cells.extend(text.char_indices().take(MAX_LEN).map(|(start, c)| {
        let bonus = if word_start(prev_char.replace(c), c) { WORD } else { 0 };
        (start, start + c.len_utf8(), fold(c), bonus)
    }));
    let m = q.len();
    let n = cells.iter().rposition(|cell| cell.2 == q[m - 1])? + 1;
    if m > n { return None; }
    if cells.iter().zip(q).all(|(cell, &letter)| cell.2 == letter) && cells[m..n].iter().all(|cell| cell.3 == 0) {
        let score = FIRST + HIT * m as i32 + RUN * (m as i32 - 1) + cells[..m].iter().map(|cell| cell.3).sum::<i32>();
        ranges.clear();
        if RANGES { ranges.push(0..cells[m - 1].1); }
        return Some(Match { score, ranges });
    }
    previous.resize(n, NONE);
    current.resize(n, NONE);
    if RANGES { parents.resize(n * m, u16::MAX); }
    for (j, &(_, _, lower, bonus)) in cells[..=n - m].iter().enumerate() {
        previous[j] = if lower != q[0] { NONE } else {
            HIT + bonus + if j == 0 { FIRST } else { -(LEAD * j as i32).min(HIT) }
        };
    }
    for (i, &qc) in q.iter().enumerate().skip(1) {
        let (mut best, mut best_at) = (NONE, u16::MAX);
        for (j, slot) in current.iter_mut().enumerate().take(n - m + i + 1).skip(i) {
            *slot = NONE;
            if j > i {
                let prev = previous[j - 2];
                if prev > NONE && prev > best { best_at = (j - 2) as u16; }
                best = (best - GAP).max(prev - GAP);
            }
            let (_, _, lower, bonus) = cells[j];
            if lower != qc { continue; }
            let own = HIT + bonus;
            let run = previous[j - 1];
            let via_run = if run > NONE { run + RUN } else { NONE };
            if via_run == NONE && best <= NONE { continue; }
            *slot = via_run.max(best) + own;
            if RANGES { parents[i * n + j] = if via_run >= best { (j - 1) as u16 } else { best_at }; }
        }
        std::mem::swap(previous, current);
    }
    let (end, total) = previous.iter().copied().enumerate().skip(m - 1).filter(|&(_, s)| s > NONE).max_by_key(|&(j, s)| (s, std::cmp::Reverse(j)))?;
    if !RANGES { return Some(Match { score: total, ranges: Vec::new() }); }
    ranges.clear();
    ranges.reserve_exact(m);
    let mut j = end;
    for i in (0..m).rev() {
        let (start, stop, ..) = cells[j];
        match ranges.last_mut() {
            Some(next) if next.start == stop => next.start = start,
            _ => ranges.push(start..stop),
        }
        if i != 0 { j = parents[i * n + j] as usize; }
    }
    ranges.reverse();
    Some(Match { score: total, ranges })
}

#[cfg(test)]
#[path = "../test/fuzzy.rs"]
mod tests;
