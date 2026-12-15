#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub start: usize,
    pub end: usize,
    pub target: String,
}

const SCHEMES: &[&str] = &["https://", "http://", "ftp://", "file://"];

pub(crate) fn tooltip(target: &str) -> String {
    let chars = target.chars().filter(|c| !c.is_control());
    if chars.clone().take(81).count() <= 80 { return chars.collect(); }
    let mut result: String = chars.clone().take(40).collect();
    result.push('…');
    let tail: Vec<_> = chars.rev().take(39).collect();
    result.extend(tail.into_iter().rev());
    result
}

fn stops(c: char) -> bool {
    c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | '`' | '|' | '\0')
}

#[cfg(test)]
thread_local! { static TAIL_INPUT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }

fn trim_tail(chars: &[char], start: usize, mut end: usize) -> usize {
    #[cfg(test)]
    TAIL_INPUT.set(TAIL_INPUT.get() + end - start);
    let mut excess = [0isize; 3];
    for c in &chars[start..end] {
        match c {
            '(' => excess[0] -= 1, ')' => excess[0] += 1,
            '[' => excess[1] -= 1, ']' => excess[1] += 1,
            '{' => excess[2] -= 1, '}' => excess[2] += 1,
            _ => {}
        }
    }
    while end > start {
        match chars[end - 1] {
            ')' if excess[0] > 0 => excess[0] -= 1,
            ']' if excess[1] > 0 => excess[1] -= 1,
            '}' if excess[2] > 0 => excess[2] -= 1,
            '.' | ',' | ';' | ':' | '!' | '?' => {}
            _ => break,
        }
        end -= 1;
    }
    end
}

fn starts_with_at(chars: &[char], at: usize, pat: &str) -> bool {
    chars.get(at..at + pat.len()).is_some_and(|text| {
        text.iter().zip(pat.bytes()).all(|(a, b)| a.eq_ignore_ascii_case(&char::from(b)))
    })
}

fn word_start(chars: &[char], at: usize) -> bool {
    at == 0 || chars[at - 1].is_whitespace() || matches!(chars[at - 1], '(' | '[' | '"' | '\'' | '=' | ':' | '<')
}

pub(crate) fn link_ranges(text: &str) -> impl Iterator<Item = std::ops::Range<usize>> + '_ {
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    let mut byte = 0;
    std::iter::from_fn(move || {
        while i < chars.len() {
            let url = SCHEMES.iter().any(|s| starts_with_at(&chars, i, s));
            let drive = i + 2 < chars.len() && chars[i].is_ascii_alphabetic() && chars[i + 1] == ':' && (chars[i + 2] == '\\' || chars[i + 2] == '/') && word_start(&chars, i);
            let unix = word_start(&chars, i)
                && ((chars[i] == '/' && chars.get(i + 1).is_some_and(|c| c.is_alphanumeric() || *c == '.' || *c == '_'))
                    || (chars[i] == '~' && chars.get(i + 1) == Some(&'/')));
            if url || drive || unix {
                let mut end = i;
                while end < chars.len() && !stops(chars[end]) {
                    end += 1;
                }
                let end = trim_tail(&chars, i, end);
                let start = byte;
                byte += chars[i..end].iter().map(|c| c.len_utf8()).sum::<usize>();
                let target = &text[start..byte];
                let valid = if url { SCHEMES.iter().any(|s| target.len() > s.len() && starts_with_at(&chars, i, s)) }
                    else if unix { target.matches('/').count() >= 2 || target.starts_with("~/") }
                    else { target.len() > 3 };
                if end > i {
                    i = end;
                    if valid { return Some(start..byte); }
                    continue;
                }
            }
            byte += chars[i].len_utf8();
            i += 1;
        }
        None
    })
}

pub fn find_links(text: &str) -> Vec<Link> {
    let (mut byte, mut character) = (0, 0);
    link_ranges(text).map(|range| {
        let start = character + text[byte..range.start].chars().count();
        let target = &text[range.clone()];
        let end = start + target.chars().count();
        byte = range.end;
        character = end;
        Link { start, end, target: target.into() }
    }).collect()
}

pub(crate) fn has_file_suffix(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(name, ext)| {
        !name.is_empty() && ext.len() <= 12
            && ext.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
            && ext.bytes().all(|b| b.is_ascii_alphanumeric())
    })
}

fn relative_locations(text: &str) -> Vec<Link> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if stops(chars[i]) {
            i += 1;
            continue;
        }
        let mut end = i;
        while end < chars.len() && !stops(chars[end]) {
            end += 1;
        }
        let mut start = i;
        while start < end && matches!(chars[start], '(' | '[' | '{') {
            start += 1;
        }
        let stop = trim_tail(&chars, start, end);
        let token: String = chars[start..stop].iter().collect();
        let (path, location) = crate::file_location::split(&token);
        if location.is_some() && !path.contains("://") && (path.contains(['/', '\\']) || has_file_suffix(path)) {
            out.push(Link { start, end: stop, target: token });
        }
        i = end;
    }
    out
}

pub fn find_local_links(text: &str) -> Vec<Link> {
    let absolute = find_links(text);
    let relative = relative_locations(text);
    if relative.is_empty() { return absolute; }
    if absolute.is_empty() { return relative; }
    let mut links = Vec::with_capacity(absolute.len() + relative.len());
    links.extend(crate::intervals::preferred(absolute, relative, |link| (link.start, link.end)));
    links
}

pub(crate) fn segments(cells: &[(usize, usize)], start: usize, end: usize) -> Vec<(usize, usize, usize)> {
    let mut out = Vec::new();
    segments_into(cells, start, end, |segment| out.push(segment));
    out
}

pub(crate) fn segments_into(cells: &[(usize, usize)], start: usize, end: usize, mut emit: impl FnMut((usize, usize, usize))) {
    let mut current: Option<(usize, usize, usize)> = None;
    for &(line, col) in cells.get(start..end).unwrap_or_default() {
        if let Some(last) = current.as_mut().filter(|last| last.0 == line) {
            last.1 = last.1.min(col);
            last.2 = last.2.max(col + 1);
        } else if let Some(last) = current.replace((line, col, col + 1)) {
            emit(last);
        }
    }
    if let Some((line, first, last)) = current {
        let next = cells.get(end).filter(|p| p.0 == line).map_or(last, |p| last.max(p.1));
        emit((line, first, next));
    }
}

#[cfg(test)]
#[path = "../test/links.rs"]
mod tests;
