#[derive(Clone, Copy)]
pub enum QuoteMode { Always, IfNeeded }

pub fn append_arg(out: &mut String, arg: &str, mode: QuoteMode) {
    if matches!(mode, QuoteMode::IfNeeded) && !arg.is_empty() && !arg.contains([' ', '\t', '\n', '"']) {
        out.push_str(arg);
        return;
    }
    out.push('"');
    let mut slashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', slashes * 2 + 1));
                out.push('"');
                slashes = 0;
            }
            _ => {
                out.extend(std::iter::repeat_n('\\', slashes));
                out.push(c);
                slashes = 0;
            }
        }
    }
    out.extend(std::iter::repeat_n('\\', slashes * 2));
    out.push('"');
}

pub fn join<'a>(args: impl Iterator<Item = &'a str> + Clone, mode: QuoteMode) -> String {
    let size = args.clone().map(|arg| arg.len() + 3).sum();
    let mut out = String::with_capacity(size);
    for arg in args {
        if !out.is_empty() { out.push(' '); }
        append_arg(&mut out, arg, mode);
    }
    out
}
