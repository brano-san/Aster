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

fn fold(c: char) -> char {
    match c {
        'A'..='Z' => c.to_ascii_lowercase(),
        '\0'..='\u{7f}' | 'а'..='я' => c,
        'А'..='Я' => char::from_u32(c as u32 + 0x20).unwrap_or(c),
        _ => c.to_lowercase().next().unwrap_or(c),
    }
}

fn query_chars(query: &str) -> impl Iterator<Item = char> + '_ {
    query.chars().filter(|c| !c.is_whitespace()).map(fold)
}

fn subsequence(query: &str, text: &str) -> bool {
    let mut wanted = query_chars(query);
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
    query: Vec<char>,
    cells: Vec<(usize, usize, char, i32)>,
    dp: Vec<(i32, usize)>,
}

thread_local! {
    static SCRATCH: std::cell::RefCell<Scratch> = std::cell::RefCell::new(Scratch::default());
}

pub fn fuzzy(query: &str, text: &str) -> Option<Match> {
    if !subsequence(query, text) {
        return None;
    }
    if query_chars(query).next().is_none() {
        return Some(Match { score: 0, ranges: Vec::new() });
    }
    SCRATCH.with(|scratch| match scratch.try_borrow_mut() {
        Ok(mut scratch) => score(query, text, &mut scratch),
        Err(_) => score(query, text, &mut Scratch::default()),
    })
}

fn score(query: &str, text: &str, scratch: &mut Scratch) -> Option<Match> {
    let Scratch { query: q, cells, dp } = scratch;
    q.clear();
    q.extend(query_chars(query));
    let mut previous = None;
    cells.clear();
    cells.extend(text.char_indices().take(MAX_LEN).map(|(start, c)| {
        let bonus = if word_start(previous.replace(c), c) { WORD } else { 0 };
        (start, start + c.len_utf8(), fold(c), bonus)
    }));
    let n = cells.len();
    if q.len() > n {
        return None;
    }
    let m = q.len();
    dp.clear();
    dp.resize(m * n, (NONE, usize::MAX));
    for (i, &qc) in q.iter().enumerate() {
        let (mut best, mut best_at) = (NONE, usize::MAX);
        for j in 0..n {
            if i > 0 && j >= 2 {
                let prev = dp[(i - 1) * n + j - 2].0;
                if prev > NONE && prev - GAP > best - GAP {
                    best_at = j - 2;
                }
                best = (best - GAP).max(prev - GAP);
            } else if i > 0 {
                best = (best - GAP).max(NONE);
            }
            let (_, _, lower, bonus) = cells[j];
            if lower != qc {
                continue;
            }
            let own = HIT + bonus;
            if i == 0 {
                dp[j].0 = own + if j == 0 { FIRST } else { -(LEAD * j as i32).min(HIT) };
                continue;
            }
            let run = if j > 0 { dp[(i - 1) * n + j - 1].0 } else { NONE };
            let (via_run, via_gap) = (if run > NONE { run + RUN } else { NONE }, best);
            if via_run == NONE && via_gap <= NONE {
                continue;
            }
            dp[i * n + j] = if via_run >= via_gap { (via_run + own, j - 1) } else { (via_gap + own, best_at) };
        }
    }
    let last = (m - 1) * n;
    let (end, total) = (0..n).map(|j| (j, dp[last + j].0)).filter(|&(_, s)| s > NONE).max_by_key(|&(j, s)| (s, std::cmp::Reverse(j)))?;
    let mut ranges: Vec<Range<usize>> = Vec::with_capacity(m);
    let mut j = end;
    for i in (0..m).rev() {
        let (start, stop, ..) = cells[j];
        match ranges.last_mut() {
            Some(next) if next.start == stop => next.start = start,
            _ => ranges.push(start..stop),
        }
        j = dp[i * n + j].1;
    }
    ranges.reverse();
    Some(Match { score: total, ranges })
}

#[cfg(test)]
#[path = "../test/fuzzy.rs"]
mod tests;
