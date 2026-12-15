#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Layout { Pane(u32), Split { horizontal: bool, first: u32, total: u32, a: Box<Self>, b: Box<Self> } }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    ListStart(u64), ListEnd(Option<u64>,bool), Listed(u64,u32,Layout,String), Enter, Exit, Session, Window(u32), Closed(u32), Name(u32,String), Tree(u32,Layout), Output(u32,Vec<u8>),
}

fn id(s: &str, prefix: char) -> Option<u32> { s.strip_prefix(prefix)?.parse().ok() }

fn number(p: &mut &[u8]) -> Option<u32> {
    let n = p.iter().position(|b| !b.is_ascii_digit()).unwrap_or(p.len());
    let v = std::str::from_utf8(&p[..n]).ok()?.parse().ok()?;
    *p = &p[n..];
    Some(v)
}

fn consume(p: &mut &[u8], b: u8) -> Option<()> { *p = p.strip_prefix(&[b])?; Some(()) }

fn tree<const KEEP: bool>(p: &mut &[u8], depth: usize, budget: &mut usize) -> Option<(u32,u32,Layout)> {
    if depth > 32 { return None; }
    *budget = budget.checked_sub(1)?;
    let w = number(p)?; consume(p,b'x')?; let h = number(p)?;
    if w == 0 || h == 0 { return None; }
    consume(p,b',')?; number(p)?; consume(p,b',')?; number(p)?;
    let tree = match p.first()? {
        b',' => { consume(p,b',')?; Layout::Pane(number(p)?) }
        b'{' | b'[' => {
            let horizontal = p[0] == b'{';
            *p = &p[1..];
            let mut children = Vec::new();
            let mut total = None::<u32>;
            loop {
                let child = tree::<KEEP>(p,depth+1,budget)?;
                let span = if horizontal { child.0 } else { child.1 };
                total = Some(match total { Some(t) => t.checked_add(1)?.checked_add(span)?, None => span });
                if KEEP { children.push(child); }
                if p.first() != Some(&b',') { break; }
                *p = &p[1..];
            }
            consume(p,if horizontal { b'}' } else { b']' })?;
            if KEEP { split(horizontal,children)? } else { Layout::Pane(0) }
        }
        _ => return None,
    };
    Some((w,h,tree))
}

fn split(horizontal: bool,mut children: Vec<(u32,u32,Layout)>) -> Option<Layout> {
    let (w,h,mut branch) = children.pop()?;
    let mut span = if horizontal { w } else { h };
    while let Some((w,h,a)) = children.pop() {
        let first = if horizontal { w } else { h };
        span = span.checked_add(first)?.checked_add(1)?;
        branch = Layout::Split { horizontal,first,total:span,a:Box::new(a),b:Box::new(branch) };
    }
    Some(branch)
}

pub fn layout(text: &str) -> Option<Layout> { parse_layout::<true>(text,&mut 256) }

fn parse_layout<const KEEP: bool>(text: &str, budget: &mut usize) -> Option<Layout> {
    if text.len() > 65536 { return None; }
    let (checksum,body) = text.split_once(',')?;
    if checksum.len() != 4 || !checksum.bytes().all(|b| b.is_ascii_hexdigit()) { return None; }
    let mut p = body.as_bytes();
    let result = tree::<KEEP>(&mut p,0,budget)?.2;
    p.is_empty().then_some(result)
}

fn unescape(mut p: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(p.len());
    while let Some((&b,rest)) = p.split_first() {
        p = rest;
        if b != b'\\' { out.push(b); continue; }
        let digits = p.get(..3)?;
        if digits[0] > b'3' || !digits.iter().all(|b| (b'0'..=b'7').contains(b)) { return None; }
        out.push((digits[0]-b'0')*64+(digits[1]-b'0')*8+(digits[2]-b'0'));
        p = &p[3..];
    }
    Some(out)
}

pub fn input(pane: u32, bytes: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut out = Vec::with_capacity(bytes.len().saturating_mul(3));
    for chunk in bytes.chunks(512) {
        write!(out,"send-keys -H -t %{pane}").unwrap();
        for b in chunk { write!(out," {b:02x}").unwrap(); }
        out.push(b'\n');
    }
    out
}

pub fn list(token: u64) -> Vec<u8> {
    format!("list-windows -F 'ASTER:{token} #{{window_id}} #{{window_layout}} #{{window_name}}'\n").into_bytes()
}

#[derive(Default)]
pub(crate) struct Reader {
    line: Vec<u8>,
    overflow: bool,
    next_list: Option<u64>,
    incomplete: bool,
    block_overflow: bool,
    listed: std::collections::BTreeMap<u64,usize>,
    layout_nodes: usize,
    skipped: usize,
    block: Option<(String, Vec<Event>)>,
    capture_next: Option<u32>,
    marker: Option<u32>,
    capture: Option<(u32,Vec<u8>,bool)>,
}

impl Reader {
    pub(crate) fn feed(&mut self, data: &[u8], mut emit: impl FnMut(Event)) -> (usize,bool) {
        let mut start = 0;
        while start < data.len() {
            let len = data[start..].iter().position(|&b| b == b'\n').unwrap_or(data.len()-start);
            if self.line.len() + len > 4*1024*1024 { self.overflow = true; self.line.clear(); }
            if !self.overflow { self.line.extend_from_slice(&data[start..start+len]); }
            start += len;
            if start == data.len() { break; }
            start += 1;
            let mut line = std::mem::take(&mut self.line);
            if line.last() == Some(&b'\r') { line.pop(); }
            if self.overflow && self.block.is_some() { self.block_overflow = true; }
            let exit = !self.overflow && self.message(&line,&mut emit);
            line.clear();
            self.line = line;
            self.overflow = false;
            if exit { return (start,true); }
        }
        (start,false)
    }

    fn message(&mut self, line: &[u8], emit: &mut impl FnMut(Event)) -> bool {
        if let Some((key,pending)) = &mut self.block {
            let end = line.strip_prefix(b"%end ").is_some_and(|s| s == key.as_bytes());
            if end || line.strip_prefix(b"%error ").is_some_and(|s| s == key.as_bytes()) {
                let (_,events) = self.block.take().unwrap();
                self.listed.clear();
                self.layout_nodes = 0;
                self.skipped = 0;
                let overflow = std::mem::take(&mut self.block_overflow);
                let complete = !std::mem::take(&mut self.incomplete) && end && !overflow;
                let captured = self.capture.is_some();
                if let Some((pane,bytes,_)) = self.capture.take() { if complete { emit(Event::Output(pane,bytes)); } }
                self.capture_next = self.marker.take().filter(|_| complete);
                let listed = events.iter().find_map(|e| if let Event::Listed(n, ..) = e { Some(*n) } else { None });
                let marker = events.iter().find_map(|e| if let Event::ListEnd(Some(n), false) = e { Some(*n) } else { None });
                let token = self.next_list.take().or(listed).or(marker);
                if let Some(marker) = marker.filter(|_| complete) {
                    self.next_list = Some(marker);
                    emit(Event::ListStart(marker));
                } else {
                    let events_empty = events.is_empty() && self.capture_next.is_none();
                    if end && !overflow { for event in events { emit(event); } }
                    if token.is_some() || !end || overflow || events_empty && !captured { emit(Event::ListEnd(token,complete)); }
                }
            } else if let Some((_,bytes,first)) = self.capture.as_mut() {
                if bytes.len().saturating_add(line.len()+2) <= 4*1024*1024 {
                    if !std::mem::replace(first,false) { bytes.extend_from_slice(b"\r\n"); }
                    bytes.extend_from_slice(line);
                } else { self.block_overflow = true; }
            } else if pending.len()+self.skipped >= 2048 {
                self.block_overflow = true;
            } else if let Some(token) = line.strip_prefix(b"ASTER-LIST ").and_then(|b| std::str::from_utf8(b).ok()).and_then(|s| s.parse().ok()) {
                pending.push(Event::ListEnd(Some(token),false));
            } else if let Some(pane) = line.strip_prefix(b"ASTER-CAPTURE ").and_then(|b| std::str::from_utf8(b).ok()).and_then(|s| id(s,'%')) {
                self.marker = Some(pane);
            } else if let Some(cursor) = line.strip_prefix(b"ASTER-CURSOR ").and_then(|b| std::str::from_utf8(b).ok()) {
                let mut words = cursor.split(' ');
                if let (Some(pane),Some(x),Some(y)) = (words.next().and_then(|s| id(s,'%')),words.next().and_then(|v| v.parse::<u16>().ok()),words.next().and_then(|v| v.parse::<u16>().ok())) {
                    pending.push(Event::Output(pane,format!("\x1b[{};{}H",u32::from(y)+1,u32::from(x)+1).into_bytes()));
                }
            } else {
                let listed = (line.len() <= 65536).then_some(line)
                    .and_then(|b| b.strip_prefix(b"ASTER:")).and_then(|b| std::str::from_utf8(b).ok()).and_then(|result| {
                        let mut words = result.splitn(4,' ');
                        let token = words.next()?.parse().ok()?;
                        let window = id(words.next()?,'@')?;
                        let text = words.next()?;
                        if self.listed.get(&token).copied().unwrap_or(0) >= 33 {
                            parse_layout::<false>(text,&mut 256)?;
                            self.skipped += 1;
                            return Some(None);
                        }
                        let mut budget = 256.min(33*256-self.layout_nodes);
                        let before = budget;
                        let tree = parse_layout::<true>(text,&mut budget)?;
                        self.layout_nodes += before-budget;
                        *self.listed.entry(token).or_default() += 1;
                        Some(Some(Event::Listed(token,window,tree,words.next().unwrap_or("").chars().take(256).collect())))
                    });
                if let Some(event) = listed { pending.extend(event); } else { self.incomplete = true; }
            }
            return false;
        }
        if !line.is_empty() && !line.starts_with(b"%") { emit(Event::Exit); return true; }
        if let Some(b) = line.strip_prefix(b"%output ") {
            if let Some(pos) = b.iter().position(|&c| c == b' ') {
                if let Some((pane,data)) = std::str::from_utf8(&b[..pos]).ok().and_then(|s| id(s,'%')).zip(unescape(&b[pos+1..])) { emit(Event::Output(pane,data)); }
            }
            return false;
        }
        let text = String::from_utf8_lossy(line);
        let mut words = text.splitn(3,' ');
        match words.next().unwrap_or("") {
            "%exit" => { emit(Event::Exit); return true; }
            "%begin" => if let Some(key) = text.strip_prefix("%begin ").filter(|s| s.len() <= 80) { self.block = Some((key.into(),Vec::new())); self.capture = self.capture_next.take().map(|p| (p,b"\x1b[2J\x1b[H".to_vec(),true)); },
            "%session-changed" => emit(Event::Session),
            cmd => if let Some(window) = words.next().and_then(|s| id(s,'@')) {
                let rest = words.next().unwrap_or("");
                match cmd {
                    "%window-add" => emit(Event::Window(window)),
                    "%window-close" => emit(Event::Closed(window)),
                    "%window-renamed" => emit(Event::Name(window,rest.chars().take(256).collect())),
                    "%layout-change" => if let Some(tree) = rest.split_ascii_whitespace().next().and_then(layout) { emit(Event::Tree(window,tree)); },
                    _ => {}
                }
            }
        }
        false
    }
}

#[cfg(test)]
#[path = "../test/multiplexer.rs"]
mod tests;
