const LAYOUT_SYMBOLS: [(char, char); 12] = [
    ('Q', '\''), ('W', ','), ('E', '.'), ('Z', ';'), ('-', '['), ('=', ']'), ('[', '/'), (']', '='), ('\'', '-'),
    ('M', ','), ('P', ';'), ('/', '-'),
];

pub fn layout_char(position: Option<char>, symbol: Option<char>) -> Option<char> {
    match symbol {
        Some(c) if c.is_ascii_alphabetic() => Some(c.to_ascii_uppercase()),
        Some(c) if position.is_some_and(|key| LAYOUT_SYMBOLS.contains(&(key, c))) => Some(c),
        _ => position,
    }
}

#[cfg(test)]
#[path = "../test/key_layout.rs"]
mod tests;
