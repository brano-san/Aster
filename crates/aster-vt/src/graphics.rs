use crate::bitmap::{self, Bitmap};
use crate::graphics_stream::Kind;
use crate::{Size, TermMode, Terminal, VtEvent};
use std::collections::{HashMap, VecDeque};
use std::io::Cursor;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

const MAX_SOURCES: usize = 1024;
const MAX_PLACEMENTS: usize = 1024;
const MAX_VIRTUALS: usize = 256;
const MAX_ADVANCE: usize = 4096;
const MIB: usize = 1024 * 1024;
static NEXT_TEXTURE: AtomicU64 = AtomicU64::new(1 << 59);

struct Prototype { placement: u32, region: Region, pixels: [u32;2] }

struct Source { key: u64, id: u32, animation: crate::image_animation::Animation, virtuals: Vec<Prototype> }

#[derive(Clone, Copy)]
struct Region { uv: [f32;4], offset: [u32;2], z: i32 }

const ENTIRE: Region = Region { uv: [0.0,0.0,1.0,1.0], offset: [0,0], z: -1 };

struct Placement {
    region: Region,
    persistent: bool,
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
struct Screen { placements: Vec<Placement> }

pub(crate) struct Graphics {
    decoder: crate::image_decoder::Decoder,
    generation: u64,
    screens: [Screen; 2],
    sources: VecDeque<Source>,
    pub(crate) partial: Option<(HashMap<String,String>, Vec<u8>)>,
    pub(crate) cap: usize,
}

impl Default for Graphics {
    fn default() -> Self { Self { generation: NEXT_TEXTURE.fetch_add(1,Ordering::Relaxed), decoder: Default::default(), screens: Default::default(), sources: VecDeque::new(), partial: None, cap: 320*MIB } }
}

impl Graphics {
    fn prune(&mut self) {
        if self.sources.iter().all(|s| s.id != 0) { return; }
        let placed = self.placed_keys();
        self.sources.retain(|source| source.id != 0 || placed.contains(&source.key));
    }

    fn placed_keys(&self) -> std::collections::HashSet<u64> {
        self.screens.iter().flat_map(|s| s.placements.iter().map(|p| p.key)).collect()
    }

    fn remove(&mut self, key: u64) {
        for screen in &mut self.screens { screen.placements.retain(|p| p.key != key); }
        self.sources.retain(|s| s.key != key);
    }

    fn usage(&self) -> usize {
        self.sources.iter().map(|s| s.animation.usage() + s.virtuals.capacity() * std::mem::size_of::<Prototype>() + std::mem::size_of::<Source>()).sum::<usize>() +
            self.screens.iter().flat_map(|s| &s.placements).map(|p| p.written.capacity() * 8 + std::mem::size_of::<Placement>()).sum::<usize>()
    }

    pub(crate) fn invalidate_decode(&mut self) {
        self.generation = NEXT_TEXTURE.fetch_add(1,Ordering::Relaxed);
    }

    pub(crate) fn reset(&mut self) {
        self.invalidate_decode();
        self.screens = Default::default();
        self.sources.clear();
        self.partial = None;
    }

    pub(crate) fn clear(&mut self, alt: bool) { self.screens[usize::from(alt)] = Screen::default(); self.partial = None; self.prune(); }
    pub(crate) fn placed(&self, alt: bool) -> bool { !self.screens[usize::from(alt)].placements.is_empty() }

    pub(crate) fn shift(&mut self, alt: bool, range: std::ops::Range<i32>, delta: i32, history: usize) {
        let screen = &mut self.screens[usize::from(alt)];
        if screen.placements.is_empty() { return; }
        let top = if range.start == 0 && delta < 0 && !alt { -(history as i32) } else { range.start };
        let old = screen.placements.len();
        screen.placements.retain_mut(|p| {
            if (range.contains(&p.row) || (p.row < 0 && top < 0)) && delta != 0 {
                p.row += delta;
                (top..range.end).contains(&p.row)
            } else { true }
        });
        if old != screen.placements.len() { self.prune(); }
    }

    pub(crate) fn overwrite(&mut self, alt: bool, row: i32, col: usize, width: usize) {
        let screen = &mut self.screens[usize::from(alt)];
        let old = screen.placements.len();
        screen.placements.retain_mut(|p| {
            if p.persistent { return true; }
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
        if old != screen.placements.len() { self.prune(); }
    }

    pub(crate) fn retain_history(&mut self, lines: usize) {
        self.screens[0].placements.retain(|p| i64::from(p.row) >= -(lines.min(i32::MAX as usize) as i64));
        self.prune();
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
        self.prune();
    }

    fn trim(&mut self) {
        while self.sources.len() > MAX_SOURCES || self.usage() > self.cap {
            let Some(source) = self.sources.front() else { break };
            self.remove(source.key);
        }
    }
}

pub(crate) fn base64(bytes: &[u8], cancel: &AtomicBool) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(bytes.len()/4*3);
    let (mut value, mut bits, mut padding) = (0u16, 0, 0);
    for (i,&b) in bytes.iter().enumerate() {
        if i % 4096 == 0 && cancel.load(Ordering::Relaxed) { return None; }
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

pub(crate) type Fields = HashMap<String,String>;

enum Protocol { Sixel(bool), Inline(Fields), Apc(Fields) }

pub type FileReader = fn(&std::path::Path, bool, usize) -> std::io::Result<Vec<u8>>;

pub(crate) struct ImageJob {
    reader: Option<crate::image_file::Request>,
    protocol: Protocol,
    data: Vec<u8>,
    start: usize,
    point: crate::Point,
    screen: usize,
    generation: u64,
    saved: bool,
    seq: u64,
}

#[derive(Default)]
pub(crate) enum DecodeMode { #[default] Immediate, Defer, Pending(Box<ImageJob>) }

type Decoded = (ImageJob, Result<Bitmap, &'static str>);

impl ImageJob {
    fn decode(mut self, cancel: &AtomicBool) -> Decoded {
        let bytes = &self.data[self.start..];
        let result = match &self.protocol {
            Protocol::Sixel(transparent) => crate::sixel::decode(bytes,*transparent,cancel).ok_or("EINVAL:invalid image"),
            Protocol::Inline(_) => base64(bytes,cancel).and_then(|b| bitmap::decode_with_cancel(Cursor::new(b),2048,cancel).ok()).ok_or("EINVAL:invalid image"),
            Protocol::Apc(f) => decode_apc(f,bytes,cancel,self.reader.take().and_then(crate::image_file::Request::authorize)),
        };
        self.data = Vec::new();
        (self,result)
    }
}

fn decode_apc(f: &Fields, bytes: &[u8], cancel: &AtomicBool, reader: Option<FileReader>) -> Result<Bitmap, &'static str> {
    let action = value(f,"a","t");
    if !matches!(action,"t"|"T"|"q"|"f") { return Err("ENOTSUP:unsupported command"); }
    let medium = value(f,"t","d");
    let file_error = "EBADF:invalid image file";
    let data = match medium {
        "d" => base64(bytes,cancel).ok_or("EINVAL:invalid encoding")?,
        "f" | "t" => {
            if bytes.len() > 128*1024 || cancel.load(Ordering::Relaxed) { return Err(file_error); }
            let name = String::from_utf8(base64(bytes, cancel).ok_or(file_error)?).map_err(|_| file_error)?;
            reader.ok_or(file_error)?(std::path::Path::new(&name), medium == "t", 36*MIB).map_err(|_| file_error)?
        }
        _ => return Err("ENOTSUP:unsupported medium"),
    };
    match value(f,"f","32") {
        "100" => bitmap::png_with_cancel(Cursor::new(data),2048,cancel),
        "24" | "32" => bitmap::raw([n(f,"s"),n(f,"v")],&data,value(f,"f","32") == "32",cancel),
        _ => return Err("ENOTSUP:unsupported format"),
    }.map_err(|_| if medium == "d" { "EINVAL:invalid image" } else { file_error })
}

fn fields(bytes: &[u8], sep: char) -> Option<Fields> {
    if bytes.len() > 4096 { return None; }
    Some(std::str::from_utf8(bytes).ok()?.split(sep).filter_map(|p| p.split_once('=')).map(|(k,v)| (k.into(),v.into())).collect())
}

fn value<'a>(f: &'a Fields, key: &str, fallback: &'a str) -> &'a str { f.get(key).map_or(fallback, String::as_str) }
pub(crate) fn n(f: &Fields, key: &str) -> u32 { value(f,key,"0").parse().unwrap_or(0) }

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

fn placement_geometry(f: &Fields, source: [u32;2], cell: [u32;2]) -> Result<(Region, [u32;2]), &'static str> {
    let origin = [n(f,"x"), n(f,"y")];
    let offset = [n(f,"X"), n(f,"Y")];
    let mut uv = [0.0;4];
    let mut crop = [0;2];
    let mut requested = [None;2];
    for axis in 0..2 {
        let extent = source[axis].checked_sub(origin[axis]).filter(|&v| v != 0).ok_or("EINVAL:invalid crop")?;
        let length = n(f,["w","h"][axis]);
        crop[axis] = if length == 0 { extent } else { length.min(extent) };
        if offset[axis] >= cell[axis] { return Err("EINVAL:invalid offset"); }
        let count = n(f,["c","r"][axis]);
        if count > 0 { requested[axis] = Some(count.checked_mul(cell[axis]).ok_or("EINVAL:invalid size")? - offset[axis]); }
        uv[axis] = origin[axis] as f32 / source[axis] as f32;
        uv[axis+2] = (origin[axis] + crop[axis]) as f32 / source[axis] as f32;
    }
    let z = value(f,"z","0").parse().map_err(|_| "EINVAL:invalid z index")?;
    Ok((Region { uv, offset, z }, scaled(crop, requested, n(f,"U") == 1)))
}

pub struct VisibleImage<'a> {
    source: u64,
    pub uv: [f32;4], pub offset: [u32;2], pub z: i32,
    pub key: u64, pub row: i32, pub column: usize, pub pixels: [u32;2], pub bitmap: &'a Bitmap,
}

impl Terminal {
    pub fn configure_images(&mut self, enabled: bool, mib: usize) {
        self.graphics.cap = if enabled { mib.min(4096).saturating_mul(MIB) } else { 0 };
        if self.graphics.cap == 0 { self.graphics.reset(); }
        self.graphics.trim();
    }

    pub fn animate_images(&mut self, now: std::time::Instant) -> Option<std::time::Instant> {
        if !self.graphics.sources.iter().any(|s| s.animation.running()) { return None; }
        let visible: std::collections::HashSet<_> = self.visible_images().map(|i| i.source).collect();
        self.graphics.sources.iter_mut().filter_map(|s| s.animation.tick(visible.contains(&s.key), now)).min()
    }

    pub fn image_memory(&self) -> usize { self.graphics.usage() }

    fn image_screen(&self) -> usize { usize::from(self.mode().contains(TermMode::ALT_SCREEN)) }

    pub fn visible_images(&self) -> impl Iterator<Item=VisibleImage<'_>> {
        let screen = &self.graphics.screens[self.image_screen()];
        let offset = self.display_offset() as i32;
        let sources: HashMap<_,_> = self.graphics.sources.iter().map(|s| (s.key,s)).collect();
        let mut images: Vec<_> = screen.placements.iter().filter_map(move |p| {
            let row = p.row + offset;
            if row >= self.size.rows as i32 || row + p.cells[1] as i32 <= 0 { return None; }
            let source = sources.get(&p.key)?;
            Some(VisibleImage { source: source.key, key: source.animation.frame().key, row, column: p.column, pixels: p.pixels, bitmap: &source.animation.frame().bitmap, uv: p.region.uv, z: p.region.z, offset: p.region.offset })
        }).collect();
        if self.graphics.sources.iter().any(|source| !source.virtuals.is_empty()) {
            let virtuals: HashMap<_,_> = self.graphics.sources.iter().filter(|s| !s.virtuals.is_empty()).map(|s| (s.id,s)).collect();
            let cell = self.cell_px();
            for row in 0..self.size.rows {
                let mut previous = None;
                self.visible_row(row, |v| {
                    previous = crate::image_placeholder::decode(v.cell, previous);
                    let Some(tile) = previous else { return };
                    let Some(source) = virtuals.get(&tile.id) else { return };
                    let Some(proto) = source.virtuals.iter().rev().find(|p| tile.placement == 0 || p.placement == tile.placement) else { return };
                    let origin = [tile.col.saturating_mul(cell[0] as usize), tile.row.saturating_mul(cell[1] as usize)];
                    let mut pixels = cell;
                    let mut uv = proto.region.uv;
                    let mut offset = [0;2];
                    for axis in 0..2 {
                        let start = origin[axis].saturating_sub(proto.region.offset[axis] as usize);
                        offset[axis] = (proto.region.offset[axis] as usize).saturating_sub(origin[axis]) as u32;
                        let available = (proto.pixels[axis] as usize).saturating_sub(start);
                        pixels[axis] = cell[axis].saturating_sub(offset[axis]).min(available as u32);
                        if pixels[axis] == 0 { return; }
                        let step = (uv[axis+2] - uv[axis]) / proto.pixels[axis] as f32;
                        uv[axis] += step * start as f32;
                        uv[axis+2] = uv[axis] + step * pixels[axis] as f32;
                    }
                    images.push(VisibleImage { source: source.key, key: source.animation.frame().key, row: row as i32, column: v.col, pixels, bitmap: &source.animation.frame().bitmap, uv, z: proto.region.z, offset });
                });
            }
        }
        images.sort_by_key(|image| image.z);
        images.into_iter()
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
        if bitmap.rgba.capacity() + std::mem::size_of::<crate::image_animation::Frame>() + std::mem::size_of::<Source>() > self.graphics.cap { return None; }
        if id != 0 {
            if let Some(key) = self.graphics.sources.iter().find(|s| s.id == id).map(|s| s.key) { self.graphics.remove(key); }
        }
        let key = NEXT_TEXTURE.fetch_add(1,Ordering::Relaxed);
        self.graphics.sources.push_back(Source { key, id, animation: crate::image_animation::Animation::new(key, bitmap), virtuals: Vec::new() });
        self.graphics.trim();
        self.graphics.sources.back().filter(|s| s.key == key).map(|s| s.key)
    }

    fn place_bitmap(&mut self, key: u64, placement: u32, pixels: [u32;2], cursor: crate::Point, region: Option<Region>) -> Option<[usize;2]> {
        let cell = self.cell_px();
        let persistent = region.is_some();
        let region = region.unwrap_or(ENTIRE);
        let cells = [pixels[0].saturating_add(region.offset[0]).div_ceil(cell[0]) as usize,pixels[1].saturating_add(region.offset[1]).div_ceil(cell[1]) as usize];
        let count = cells[0].checked_mul(cells[1])?;
        if count == 0 || count > 4*MIB || (!persistent && cells[1] > MAX_ADVANCE) { return None; }
        let i = self.image_screen();
        let screen = &mut self.graphics.screens[i];
        if placement != 0 { screen.placements.retain(|p| p.key != key || p.placement != placement); }
        if screen.placements.len() >= MAX_PLACEMENTS { return None; }
        screen.placements.push(Placement { region, persistent, key, placement, row: cursor.line.0, column: cursor.column.0, cells, pixels, written: if persistent { Vec::new() } else { vec![0;count.div_ceil(64)] }, remaining: count });
        self.graphics.trim();
        self.graphics.screens[i].placements.last().filter(|p| p.key == key).map(|_| cells)
    }

    fn advance_image(&mut self, rows: usize, column: usize, saved: bool, seq: u64) {
        let lines = rows.min(self.options.scrollback.saturating_add(self.size.rows).saturating_add(1));
        let block = [b'\n';1024];
        for _ in 0..lines/1024 { self.parse_text(&block,saved,seq); }
        self.parse_text(&block[..lines%1024],saved,seq);
        self.parse_text(format!("\x1b[{}G",column+1).as_bytes(),saved,seq);
    }

    pub fn feed_shared(shared: &crate::FairMutex<Self>, bytes: &[u8], diagnostic: impl FnMut(&[u8],Vec<u8>)) {
        Self::feed_shared_with(shared,bytes,diagnostic,|job| {
            let decoder = shared.lock().graphics.decoder.clone();
            decoder.submit(move |cancel| job.decode(cancel)).wait(std::time::Duration::from_secs(2))
        });
    }

    fn feed_shared_with(shared: &crate::FairMutex<Self>, mut bytes: &[u8], mut diagnostic: impl FnMut(&[u8],Vec<u8>), mut decode: impl FnMut(ImageJob) -> Option<Decoded>) {
        while !bytes.is_empty() {
            let job = {
                let mut terminal = shared.lock();
                let end = terminal.graphics_stream.next_image_boundary(bytes);
                terminal.image_decode = DecodeMode::Defer;
                let clean = terminal.feed_session_output(&bytes[..end]);
                diagnostic(&clean,terminal.diagnostic_tail());
                bytes = &bytes[end..];
                std::mem::take(&mut terminal.image_decode)
            };
            if let DecodeMode::Pending(job) = job {
                if let Some((job,result)) = decode(*job) {
                    let mut terminal = shared.lock();
                    if terminal.graphics.cap > 0 && terminal.image_screen() == job.screen
                        && terminal.graphics.generation == job.generation && terminal.output_seq == job.seq {
                        terminal.finish_image(job,result);
                        terminal.bump();
                    }
                }
            }
        }
    }

    pub(crate) fn receive_image(&mut self, kind: Kind, prefix: &[u8], mut data: Vec<u8>, saved: bool, seq: u64) {
        let (protocol,start) = match kind {
            Kind::Sixel => {
                let params = &prefix[2..prefix.len()-1];
                (Protocol::Sixel(params.split(|&b| b == b';').nth(1) == Some(b"1".as_slice())),0)
            }
            Kind::Inline => {
                let Some(colon) = data.iter().position(|&b| b == b':') else { return };
                let Some(f) = fields(&data[..colon],';') else { return };
                if n(&f,"inline") != 1 { return; }
                (Protocol::Inline(f),colon+1)
            }
            Kind::Apc => {
                let mid = data.iter().position(|&b| b == b';').unwrap_or(data.len());
                let Some(mut f) = fields(&data[..mid],',') else { return };
                let more = n(&f,"m") == 1;
                let mut start = (mid+1).min(data.len());
                if let Some((original,mut partial)) = self.graphics.partial.take() {
                    if partial.len().saturating_add(data.len()-start) > 48*MIB { return; }
                    partial.extend_from_slice(&data[start..]);
                    f = original;
                    data = partial;
                    start = 0;
                }
                if more {
                    data.drain(..start);
                    self.graphics.partial = Some((f,data));
                    return;
                }
                (Protocol::Apc(f),start)
            }
        };
        let immediate = matches!(&protocol,Protocol::Apc(f) if matches!(value(f,"a","t"), "p"|"d"|"a"|"c"));
        let file = matches!(&protocol, Protocol::Apc(f) if matches!(value(f, "t", "d"), "f" | "t"));
        let reader = if file && !saved && !self.listener.replaying.load(Ordering::Relaxed) && matches!(self.image_decode,DecodeMode::Defer) { self.image_file_request() } else { None };
        let job = ImageJob { generation:self.graphics.generation,reader,protocol,data,start,saved,seq,point:self.term.grid().cursor.point,screen:self.image_screen() };
        if immediate { self.finish_image(job,Err("EINVAL:no payload")); }
        else if matches!(self.image_decode,DecodeMode::Defer) { self.image_decode = DecodeMode::Pending(Box::new(job)); }
        else { let (job,result) = job.decode(&AtomicBool::new(false)); self.finish_image(job,result); }
    }

    fn finish_image(&mut self, job: ImageJob, result: Result<Bitmap,&'static str>) {
        let ImageJob { protocol, point, saved, seq, .. } = job;
        let (requested,preserve) = match protocol {
            Protocol::Sixel(_) => ([None,None],true),
            Protocol::Inline(f) => {
                let [w,h] = self.cell_px();
                ([dimension(value(&f,"width","auto"),w,self.size.cols),dimension(value(&f,"height","auto"),h,self.size.rows)],value(&f,"preserveAspectRatio","1") != "0")
            }
            Protocol::Apc(f) => {
                let id = n(&f,"i");
                let number = f.get("I").and_then(|v| v.parse::<u32>().ok());
                let p = n(&f,"p");
                let quiet = n(&f,"q");
                let result = self.apply_apc(&f,result,point,saved,seq);
                if quiet < 2 && (quiet == 0 || result.is_err()) && (f.contains_key("i") || number.is_some() || value(&f,"a","t") == "q") {
                    let placement = if p == 0 { String::new() } else { format!(",p={p}") };
                    let identifier = number.filter(|_| !f.contains_key("i")).map_or_else(|| format!("i={id}"), |n| format!("I={n}"));
                    self.reply_image(format!("\x1b_G{identifier}{placement};{}\x1b\\",result.err().unwrap_or("OK")));
                }
                return;
            }
        };
        let Ok(bitmap) = result else { return };
        let pixels = scaled(bitmap.source_size,requested,preserve);
        if let Some(key) = self.store_bitmap(0,bitmap) {
            if let Some(cells) = self.place_bitmap(key,0,pixels,point,None) { self.advance_image(cells[1],0,saved,seq); }
            else { self.graphics.remove(key); }
        }
    }

    fn apply_apc(&mut self, f: &Fields, bitmap: Result<Bitmap,&'static str>, point: crate::Point, saved: bool, seq: u64) -> Result<(), &'static str> {
        let i = self.image_screen();
        let id = n(f,"i");
        let placement = n(f,"p");
        let action = value(f,"a","t");
        if action == "d" {
            let mode = value(f,"d","a");
            let matching: std::collections::HashSet<_> = self.graphics.sources.iter().filter(|s| s.id == id).map(|s| s.key).collect();
            let screen = &mut self.graphics.screens[i];
            let mut keys = std::collections::HashSet::new();
            screen.placements.retain(|p| {
                let remove = match mode {
                    "a" | "A" => true,
                    "i" | "I" => matching.contains(&p.key) && (placement == 0 || placement == p.placement),
                    "c" | "C" => (p.row..p.row+p.cells[1] as i32).contains(&point.line.0) && (p.column..p.column+p.cells[0]).contains(&point.column.0),
                    _ => false,
                };
                if remove { keys.insert(p.key); }
                !remove
            });
            if matches!(mode,"i"|"I") {
                for source in self.graphics.sources.iter_mut().filter(|s| s.id == id) {
                    source.virtuals.retain(|v| placement != 0 && v.placement != placement);
                }
            }
            if matches!(mode,"A"|"I"|"C") {
                let placed = self.graphics.placed_keys();
                self.graphics.sources.retain(|s| {
                    let delete = mode == "A" || (mode == "I" && s.id == id && placement == 0) || keys.contains(&s.key);
                    !delete || !s.virtuals.is_empty() || placed.contains(&s.key)
                });
            }
            self.graphics.prune();
            return Ok(());
        }
        if matches!(action, "a" | "c" | "f") {
            let room = self.graphics.cap.saturating_sub(self.graphics.usage());
            let source = self.graphics.sources.iter_mut().find(|s| s.id == id).ok_or("ENOENT:image not found")?;
            let key = NEXT_TEXTURE.fetch_add(1,Ordering::Relaxed);
            match action {
                "f" => source.animation.load(f, bitmap?, room, key)?,
                "c" => source.animation.compose(f, key)?,
                _ => source.animation.control(f)?,
            }
            self.graphics.trim();
            return Ok(());
        }
        let (key,size) = if action == "p" {
            let src = self.graphics.sources.iter().rev().find(|s| s.id == id).ok_or("ENOENT:image not found")?;
            (src.key,src.animation.root().source_size)
        } else {
            let bitmap = bitmap?;
            if action == "q" { return Ok(()); }
            let size = bitmap.source_size;
            (self.store_bitmap(id,bitmap).ok_or("ENOMEM:image limit")?,size)
        };
        if matches!(action,"T"|"p") {
            let cell = self.cell_px();
            let (region, pixels) = placement_geometry(f, size, cell)?;
            if n(f,"U") == 1 {
                let src = self.graphics.sources.iter_mut().find(|s| s.key == key).ok_or("ENOENT:image not found")?;
                src.virtuals.retain(|p| p.placement != placement);
                if src.virtuals.len() >= MAX_VIRTUALS { return Err("ENOMEM:placement limit"); }
                src.virtuals.push(Prototype { placement, region, pixels });
                self.graphics.trim();
                return self.graphics.sources.iter().any(|s| s.key == key).then_some(()).ok_or("ENOMEM:image limit");
            }
            if n(f,"C") != 1 && pixels[1].saturating_add(region.offset[1]).div_ceil(cell[1]) as usize > MAX_ADVANCE {
                return Err("EINVAL:invalid placement");
            }
            let cells = self.place_bitmap(key,placement,pixels,point,Some(region)).ok_or("EINVAL:invalid placement")?;
            if n(f,"C") != 1 { self.advance_image(cells[1]-1,(point.column.0 + cells[0]).min(self.size.cols-1),saved,seq); }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../test/graphics.rs"]
mod tests;
