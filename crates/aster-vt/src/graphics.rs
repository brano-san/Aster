use crate::bitmap::{self, Bitmap};
use crate::graphics_stream::Kind;
use crate::{Size, TermMode, Terminal, VtEvent};
use std::collections::{HashMap, VecDeque};
use std::io::Cursor;
use std::sync::atomic::{AtomicU64, Ordering};

const MIB: usize = 1024 * 1024;
static NEXT_TEXTURE: AtomicU64 = AtomicU64::new(1 << 59);

struct Source { key: u64, id: u32, bitmap: Bitmap }

struct Placement {
    key: u64,
    placement: u32,
    row: i32,
    column: usize,
    cells: [usize; 2],
    pixels: [u32; 2],
    written: Vec<u64>,
    remaining: usize,
}

#[derive(Default)]
struct Screen { sources: VecDeque<Source>, placements: Vec<Placement> }

impl Screen {
    fn prune(&mut self) {
        self.sources.retain(|source| source.id != 0 || self.placements.iter().any(|p| p.key == source.key));
    }

    fn remove(&mut self, key: u64) {
        self.placements.retain(|p| p.key != key);
        self.sources.retain(|s| s.key != key);
    }

    fn usage(&self) -> usize {
        self.sources.iter().map(|s| s.bitmap.rgba.capacity() + std::mem::size_of::<Source>()).sum::<usize>()
            + self.placements.iter().map(|p| p.written.capacity() * 8 + std::mem::size_of::<Placement>()).sum::<usize>()
    }
}

pub(crate) struct Graphics {
    screens: [Screen; 2],
    partial: Option<(HashMap<String,String>, Vec<u8>)>,
    pub(crate) cap: usize,
}

impl Default for Graphics {
    fn default() -> Self { Self { screens: Default::default(), partial: None, cap: 320*MIB } }
}

impl Graphics {
    pub(crate) fn clear(&mut self, alt: bool) { self.screens[usize::from(alt)] = Screen::default(); self.partial = None; }
    pub(crate) fn placed(&self, alt: bool) -> bool { !self.screens[usize::from(alt)].placements.is_empty() }

    pub(crate) fn shift(&mut self, alt: bool, range: std::ops::Range<i32>, delta: i32, history: usize) {
        let screen = &mut self.screens[usize::from(alt)];
        if screen.placements.is_empty() { return; }
        let top = if range.start == 0 && delta < 0 && !alt { -(history as i32) } else { range.start };
        screen.placements.retain_mut(|p| {
            if (range.contains(&p.row) || (p.row < 0 && top < 0)) && delta != 0 {
                p.row += delta;
                (top..range.end).contains(&p.row)
            } else { true }
        });
        screen.prune();
    }

    pub(crate) fn overwrite(&mut self, alt: bool, row: i32, col: usize, width: usize) {
        let screen = &mut self.screens[usize::from(alt)];
        let old = screen.placements.len();
        screen.placements.retain_mut(|p| {
            let y = row - p.row;
            if y >= 0 && (y as usize) < p.cells[1] {
                for x in col.max(p.column)..(col+width).min(p.column + p.cells[0]) {
                    let i = y as usize * p.cells[0] + x - p.column;
                    let mask = 1u64 << (i % 64);
                    if p.written[i/64] & mask == 0 { p.written[i/64] |= mask; p.remaining -= 1; }
                }
            }
            p.remaining > 0
        });
        if old != screen.placements.len() { screen.prune(); }
    }

    pub(crate) fn anchor_resize(&self, marks: &mut crate::command_marks::Marks) {
        for (index, p) in self.screens[0].placements.iter().enumerate() { marks.anchor_match((1 << 63) | index as u64,p.row); }
    }

    pub(crate) fn finish_resize(&mut self, marks: &mut crate::command_marks::Marks, rows: usize) {
        let mut index = 0u64;
        self.screens[0].placements.retain_mut(|p| {
            let id = (1 << 63) | index;
            index += 1;
            let row = marks.match_row(id);
            marks.remove_match(id);
            if let Some(row) = row { p.row = row; true } else { false }
        });
        self.screens[1].placements.retain(|p| p.row < rows as i32);
        for screen in &mut self.screens { screen.prune(); }
    }

    fn trim(&mut self) {
        let mut used = self.screens.iter().map(Screen::usage).sum::<usize>();
        while used > self.cap {
            let Some((i, key)) = self.screens.iter().enumerate().filter_map(|(i,s)| Some((i,s.sources.front()?.key))).min_by_key(|e| e.1) else { break };
            let old = self.screens[i].usage();
            self.screens[i].remove(key);
            used -= old - self.screens[i].usage();
        }
    }
}

fn base64(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(bytes.len()/4*3);
    let (mut value, mut bits, mut padding) = (0u16, 0, 0);
    for &b in bytes {
        if b.is_ascii_whitespace() { continue; }
        if b == b'=' { padding += 1; if padding > 2 { return None; } continue; }
        if padding > 0 { return None; }
        let n = match b { b'A'..=b'Z' => b-b'A', b'a'..=b'z' => b-b'a'+26, b'0'..=b'9' => b-b'0'+52, b'+' => 62, b'/' => 63, _ => return None };
        value = (value << 6) | u16::from(n);
        bits += 6;
        if bits >= 8 { bits -= 8; out.push((value >> bits) as u8); value &= (1 << bits)-1; }
    }
    (value == 0 && bits < 6 && (padding == 0 || padding*2 == bits)).then_some(out)
}

type Fields = HashMap<String,String>;

fn fields(bytes: &[u8], sep: char) -> Option<Fields> {
    if bytes.len() > 4096 { return None; }
    Some(std::str::from_utf8(bytes).ok()?.split(sep).filter_map(|p| p.split_once('=')).map(|(k,v)| (k.into(),v.into())).collect())
}

fn value<'a>(f: &'a Fields, key: &str, fallback: &'a str) -> &'a str { f.get(key).map_or(fallback, String::as_str) }
fn n(f: &Fields, key: &str) -> u32 { value(f,key,"0").parse().unwrap_or(0) }

fn dimension(value: &str, cell: u32, page: usize) -> Option<u32> {
    if let Some(px) = value.strip_suffix("px") { px.parse().ok() }
    else if let Some(percent) = value.strip_suffix('%') { Some(percent.parse::<u32>().ok()?.saturating_mul(cell).saturating_mul(page as u32)/100) }
    else { value.parse::<u32>().ok()?.checked_mul(cell) }.filter(|&v| v > 0)
}

fn scaled(source: [u32;2], requested: [Option<u32>;2], preserve: bool) -> [u32;2] {
    let scale = |n: u32, to: u32, from: u32| ((u64::from(n)*u64::from(to)/u64::from(from)).clamp(1,u64::from(u32::MAX))) as u32;
    match requested {
        [Some(w),Some(h)] if preserve => [w.min(scale(source[0],h,source[1])),h.min(scale(source[1],w,source[0]))],
        [Some(w),Some(h)] => [w,h],
        [Some(w),None] => [w,scale(source[1],w,source[0])],
        [None,Some(h)] => [scale(source[0],h,source[1]),h],
        _ => source,
    }
}

pub struct VisibleImage<'a> {
    pub key: u64, pub row: i32, pub column: usize, pub pixels: [u32;2], pub bitmap: &'a Bitmap,
}

impl Terminal {
    pub fn configure_images(&mut self, enabled: bool, mib: usize) {
        self.graphics.cap = if enabled { mib.min(4096).saturating_mul(MIB) } else { 0 };
        if self.graphics.cap == 0 { self.graphics.clear(false); self.graphics.clear(true); }
        self.graphics.trim();
    }

    pub fn image_memory(&self) -> usize { self.graphics.screens.iter().map(Screen::usage).sum() }

    fn image_screen(&self) -> usize { usize::from(self.mode().contains(TermMode::ALT_SCREEN)) }

    pub fn visible_images(&self) -> impl Iterator<Item=VisibleImage<'_>> {
        let screen = &self.graphics.screens[self.image_screen()];
        let offset = self.display_offset() as i32;
        screen.placements.iter().filter_map(move |p| {
            let row = p.row + offset;
            if row >= self.size.rows as i32 || row + p.cells[1] as i32 <= 0 { return None; }
            let source = screen.sources.iter().find(|s| s.key == p.key)?;
            Some(VisibleImage { key: p.key, row, column: p.column, pixels: p.pixels, bitmap: &source.bitmap })
        })
    }

    pub(crate) fn image_dump(&self, dump: &mut String) {
        use std::fmt::Write;
        for (index, screen) in self.graphics.screens.iter().enumerate() {
            for p in &screen.placements {
                let _ = writeln!(dump,"Image {} placement {} screen {} row {} column {} {}x{} px",p.key,p.placement,index,p.row,p.column,p.pixels[0],p.pixels[1]);
            }
        }
    }

    fn cell_px(&self) -> [u32;2] {
        let cell = self.cell.load(Ordering::Relaxed);
        let pair = [cell >> 16, cell & 65535];
        if pair.contains(&0) { [8,16] } else { pair }
    }

    fn reply_image(&self, reply: String) {
        if !self.listener.replaying.load(Ordering::Relaxed) { (self.listener.sink)(VtEvent::Write(reply.into_bytes())); }
    }

    pub(crate) fn image_query(&self, kind: u8) {
        let [w,h] = self.cell_px();
        let Size {cols, rows} = self.size;
        self.reply_image(if kind == 1 { "\x1b[?1;0;256S".into() } else { format!("\x1b[?2;0;{};{}S",cols*w as usize,rows*h as usize) });
    }

    fn store_bitmap(&mut self, id: u32, bitmap: Bitmap) -> Option<u64> {
        if bitmap.rgba.len() + std::mem::size_of::<Source>() > self.graphics.cap { return None; }
        let i = self.image_screen();
        let screen = &mut self.graphics.screens[i];
        if id != 0 {
            if let Some(key) = screen.sources.iter().find(|s| s.id == id).map(|s| s.key) { screen.remove(key); }
        }
        let key = NEXT_TEXTURE.fetch_add(1,Ordering::Relaxed);
        screen.sources.push_back(Source { key, id, bitmap });
        self.graphics.trim();
        Some(key)
    }

    fn place_bitmap(&mut self, key: u64, placement: u32, pixels: [u32;2]) -> Option<[usize;2]> {
        let cell = self.cell_px();
        let cells = [pixels[0].div_ceil(cell[0]) as usize,pixels[1].div_ceil(cell[1]) as usize];
        let count = cells[0].checked_mul(cells[1])?;
        if count == 0 || count > 4*MIB { return None; }
        let cursor = self.term.grid().cursor.point;
        let i = self.image_screen();
        let screen = &mut self.graphics.screens[i];
        if placement != 0 { screen.placements.retain(|p| p.key != key || p.placement != placement); }
        screen.placements.push(Placement { key, placement, row: cursor.line.0, column: cursor.column.0, cells, pixels, written: vec![0;count.div_ceil(64)], remaining: count });
        self.graphics.trim();
        Some(cells)
    }

    fn advance_image(&mut self, rows: usize, column: usize, saved: bool, seq: u64) {
        let lines = rows.min(self.options.scrollback.saturating_add(self.size.rows).saturating_add(1));
        let block = [b'\n';1024];
        for _ in 0..lines/1024 { self.parse_text(&block,saved,seq); }
        self.parse_text(&block[..lines%1024],saved,seq);
        self.parse_text(format!("\x1b[{}G",column+1).as_bytes(),saved,seq);
    }

    pub(crate) fn receive_image(&mut self, kind: Kind, prefix: &[u8], bytes: &[u8], saved: bool, seq: u64) {
        if kind == Kind::Apc { self.apc(bytes,saved,seq); return; }
        let (bitmap,requested,preserve) = if kind == Kind::Sixel {
            let params = &prefix[2..prefix.len()-1];
            let transparent = params.split(|&b| b == b';').nth(1) == Some(b"1".as_slice());
            let Some(bitmap) = crate::sixel::decode(bytes,transparent) else { return };
            (bitmap,[None,None],true)
        } else {
            let Some(colon) = bytes.iter().position(|&b| b == b':') else { return };
            let Some(f) = fields(&bytes[..colon],';') else { return };
            if n(&f,"inline") != 1 { return; }
            let Some(data) = base64(&bytes[colon+1..]) else { return };
            let Ok(bitmap) = bitmap::decode(Cursor::new(data),2048) else { return };
            let [w,h] = self.cell_px();
            (bitmap,[dimension(value(&f,"width","auto"),w,self.size.cols),dimension(value(&f,"height","auto"),h,self.size.rows)],value(&f,"preserveAspectRatio","1") != "0")
        };
        let pixels = scaled(bitmap.source_size,requested,preserve);
        if let Some(key) = self.store_bitmap(0,bitmap) {
            if let Some(cells) = self.place_bitmap(key,0,pixels) { self.advance_image(cells[1],0,saved,seq); }
            else { let i = self.image_screen(); self.graphics.screens[i].remove(key); }
        }
    }

    fn apc(&mut self, data: &[u8], saved: bool, seq: u64) {
        let mid = data.iter().position(|&b| b == b';').unwrap_or(data.len());
        let Some(mut f) = fields(&data[..mid],',') else { return };
        let more = n(&f,"m") == 1;
        let payload = data.get(mid+1..).unwrap_or_default();
        let mut bytes = Vec::new();
        if let Some((original,partial)) = self.graphics.partial.take() { f = original; bytes = partial; }
        if bytes.len().saturating_add(payload.len()) > 48*MIB { return; }
        bytes.extend_from_slice(payload);
        if more { self.graphics.partial = Some((f,bytes)); return; }
        let id = n(&f,"i");
        let p = n(&f,"p");
        let quiet = n(&f,"q");
        let result = self.apply_apc(&f,&bytes,saved,seq);
        if quiet < 2 && (quiet == 0 || result.is_err()) && (id != 0 || result.is_err() || value(&f,"a","t") == "q") {
            let placement = if p == 0 { String::new() } else { format!(",p={p}") };
            self.reply_image(format!("\x1b_Gi={id}{placement};{}\x1b\\",result.err().unwrap_or("OK")));
        }
    }

    fn apply_apc(&mut self, f: &Fields, bytes: &[u8], saved: bool, seq: u64) -> Result<(), &'static str> {
        let i = self.image_screen();
        let id = n(f,"i");
        let placement = n(f,"p");
        let action = value(f,"a","t");
        let point = self.term.grid().cursor.point;
        if action == "d" {
            let mode = value(f,"d","a");
            let screen = &mut self.graphics.screens[i];
            let mut keys = std::collections::HashSet::new();
            screen.placements.retain(|p| {
                let remove = match mode {
                    "a" | "A" => true,
                    "i" | "I" => screen.sources.iter().any(|s| s.key == p.key && s.id == id) && (placement == 0 || placement == p.placement),
                    "c" | "C" => (p.row..p.row+p.cells[1] as i32).contains(&point.line.0) && (p.column..p.column+p.cells[0]).contains(&point.column.0),
                    _ => false,
                };
                if remove { keys.insert(p.key); }
                !remove
            });
            if matches!(mode,"A"|"I"|"C") { screen.sources.retain(|s| !(mode == "A" || (mode == "I" && s.id == id && placement == 0) || keys.contains(&s.key)) || screen.placements.iter().any(|p| p.key == s.key)); }
            screen.prune();
            return Ok(());
        }
        let (key,size) = if action == "p" {
            let src = self.graphics.screens[i].sources.iter().rev().find(|s| s.id == id).ok_or("ENOENT:image not found")?;
            (src.key,src.bitmap.source_size)
        } else {
            if !matches!(action,"t"|"T"|"q") || value(f,"t","d") != "d" { return Err("ENOTSUP:unsupported command"); }
            let data = base64(bytes).ok_or("EINVAL:invalid encoding")?;
            let bitmap = match value(f,"f","32") {
                "100" => bitmap::png(Cursor::new(data),2048),
                "24" | "32" => bitmap::raw([n(f,"s"),n(f,"v")],&data,value(f,"f","32") == "32"),
                _ => return Err("ENOTSUP:unsupported format"),
            }.map_err(|_| "EINVAL:invalid image")?;
            if action == "q" { return Ok(()); }
            let size = bitmap.source_size;
            (self.store_bitmap(id,bitmap).ok_or("ENOMEM:image limit")?,size)
        };
        if matches!(action,"T"|"p") {
            let cell = self.cell_px();
            let requested = [n(f,"c").checked_mul(cell[0]).filter(|&v| v>0),n(f,"r").checked_mul(cell[1]).filter(|&v| v>0)];
            let cells = self.place_bitmap(key,placement,scaled(size,requested,false)).ok_or("EINVAL:invalid placement")?;
            if n(f,"C") != 1 { self.advance_image(cells[1]-1,(point.column.0 + cells[0]).min(self.size.cols-1),saved,seq); }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../test/graphics.rs"]
mod tests;
