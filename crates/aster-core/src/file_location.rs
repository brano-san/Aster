#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Location {
    pub line: u32,
    pub column: Option<u32>,
}

fn number(text: &str) -> Option<u32> {
    (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())).then(|| text.parse().ok()).flatten().filter(|&n| n > 0)
}

fn colon_suffix(target: &str) -> Option<(&str, Location)> {
    let trimmed = target.strip_suffix(':').unwrap_or(target);
    let (head, last) = trimmed.rsplit_once(':')?;
    numbered(head, last)
}

fn numbered<'a>(head: &'a str, last: &str) -> Option<(&'a str, Location)> {
    let last = number(last)?;
    let (path, location) = match head.rsplit_once(':') {
        Some((path, line)) if number(line).is_some() && path.len() > 1 => (path, Location { line: number(line)?, column: Some(last) }),
        _ => (head, Location { line: last, column: None }),
    };
    (path.len() > 1).then_some((path, location))
}

pub(crate) fn quoted_path<'a>(body: &'a str, suffix: &str) -> Option<&'a str> {
    let Some(suffix) = suffix.strip_prefix(':') else { return Some(split(body).0) };
    if let Some((line, col)) = suffix.split_once(':') {
        number(line)?;
        number(col)?;
        Some(body)
    } else {
        numbered(body, suffix).map(|(path, _)| path)
    }
}

fn paren_suffix(target: &str) -> Option<(&str, Location)> {
    let (path, inner) = target.strip_suffix(')')?.rsplit_once('(')?;
    let (line, column) = match inner.split_once(',') {
        Some((line, column)) => (number(line.trim())?, Some(number(column.trim())?)),
        None => (number(inner)?, None),
    };
    (!path.is_empty() && !path.ends_with([' ', '\t'])).then_some((path, Location { line, column }))
}

pub fn split(target: &str) -> (&str, Option<Location>) {
    if target.contains("://") {
        return (target, None);
    }
    match paren_suffix(target).or_else(|| colon_suffix(target)) {
        Some((path, location)) => (path, Some(location)),
        None => (target, None),
    }
}

fn words(template: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    let mut started = false;
    for c in template.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            c if c.is_whitespace() && !quoted => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            c => {
                word.push(c);
                started = true;
            }
        }
    }
    if started {
        words.push(word);
    }
    words
}

pub fn editor_command(template: &str, path: &str, location: Option<Location>) -> Option<(String, Vec<String>)> {
    let mut words = words(template).into_iter();
    let program = words.next().filter(|program| !program.is_empty())?;
    let mut args = Vec::new();
    let mut has_path = false;
    for word in words {
        let word = match location {
            Some(_) => word,
            None => word.replace(":{line}", "").replace(":{column}", ""),
        };
        if location.is_none() && (word.contains("{line}") || word.contains("{column}")) {
            continue;
        }
        has_path |= word.contains("{path}");
        let line = location.map_or(String::new(), |l| l.line.to_string());
        let column = location.map_or(String::new(), |l| l.column.unwrap_or(1).to_string());
        args.push(word.replace("{line}", &line).replace("{column}", &column).replace("{path}", path));
    }
    if !has_path {
        args.push(path.to_owned());
    }
    Some((program, args))
}

#[cfg(test)]
#[path = "../test/file_location.rs"]
mod tests;
