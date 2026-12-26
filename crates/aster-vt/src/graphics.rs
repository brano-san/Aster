use crate::bitmap::{self, Bitmap};
use crate::graphics_stream::Kind;
use crate::{Size, TermMode, Terminal, VtEvent};
use std::collections::{HashMap, VecDeque};
use std::io::Cursor;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

#[cfg(test)]
std::thread_local!(static VISITED_TILES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

const MAX_SOURCES: usize = 1024;
const MAX_PLACEMENTS: usize = 1024;
const MAX_VIRTUALS: usize = 256;
const MAX_ADVANCE: usize = 4096;
const MIB: usize = 1024 * 1024;
static NEXT_TEXTURE: AtomicU64 = AtomicU64::new(1 << 59);

#[derive(Clone, Copy)]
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

impl Placement {
    fn overwrite(&mut self, row: i32, columns: std::ops::Range<usize>) {
        let y = (row - self.row) as usize;
        for x in columns.start.max(self.column)..columns.end.min(self.column + self.cells[0]) {
            let i = y * self.cells[0] + x - self.column;
            let mask = 1u64 << (i % 64);
            if self.written[i/64] & mask == 0 { self.written[i/64] |= mask; self.remaining -= 1; }
        }
    }

    fn new(key: u64, placement: u32, pixels: [u32;2], cursor: crate::Point, region: Option<Region>, cell: [u32;2], advance: bool) -> Option<Self> {
        let persistent = region.is_some();
        let region = region.unwrap_or(ENTIRE);
        let cells = std::array::from_fn(|i| pixels[i].saturating_add(region.offset[i]).div_ceil(cell[i]) as usize);
        let count = cells[0].checked_mul(cells[1])?;
        if count == 0 || count > 4*MIB || (advance && cells[1] > MAX_ADVANCE) { return None; }
        let written = if persistent { Vec::new() } else { vec![0;count.div_ceil(64)] };
        Some(Self { region, persistent, key, placement, row: cursor.line.0, column: cursor.column.0, cells, pixels, written, remaining: count })
    }

    fn usage(&self) -> usize { self.written.capacity() * 8 + std::mem::size_of::<Self>() }
}

impl Source {
    fn new(id: u32, bitmap: Bitmap) -> Self {
        let key = NEXT_TEXTURE.fetch_add(1,Ordering::Relaxed);
        Self { key, id, animation: crate::image_animation::Animation::new(key, bitmap), virtuals: Vec::new() }
    }

    fn usage(&self) -> usize {
        self.animation.usage() + self.virtuals.capacity() * std::mem::size_of::<Prototype>() + std::mem::size_of::<Self>()
    }
}

#[derive(Default)]
struct Screen {
    placements: Vec<Placement>,
    overwrite_row: Option<i32>,
    candidates: Vec<u16>,
    #[cfg(test)]
    overwrite_visits: usize,
}

impl Screen {
    fn edit(&mut self) -> &mut Vec<Placement> {
        self.overwrite_row = None;
        &mut self.placements
    }

    fn overwrite(&mut self, row: i32, col: usize, width: usize) -> bool {
        if self.overwrite_row != Some(row) {
            self.overwrite_row = Some(row);
            self.candidates.clear();
            #[cfg(test)]
            { self.overwrite_visits += self.placements.len(); }
            self.candidates.extend(self.placements.iter().enumerate().filter_map(|(i,p)| {
                (!p.persistent && row >= p.row && ((row - p.row) as usize) < p.cells[1]).then_some(i as u16)
            }));
        }
        let mut removed = false;
        for &index in &self.candidates {
            let p = &mut self.placements[usize::from(index)];
            p.overwrite(row, col..col + width);
            removed |= p.remaining == 0;
        }
        if removed { self.edit().retain(|p| p.remaining > 0); }
        removed
    }
}

pub(crate) struct Graphics {
    decoder: crate::image_decoder::Decoder,
    generation: u64,
    screens: [Screen; 2],
    layout: std::sync::Mutex<Option<ImageLayout>>,
    sources: VecDeque<Source>,
    pub(crate) partial: Option<(HashMap<String,String>, Vec<u8>)>,
    pub(crate) begun_after_held_text: bool,
    pub(crate) cap: usize,
}

impl Default for Graphics {
    fn default() -> Self { Self { generation: NEXT_TEXTURE.fetch_add(1,Ordering::Relaxed), decoder: Default::default(), layout: Default::default(), screens: Default::default(), sources: VecDeque::new(), partial: None, begun_after_held_text: false, cap: 320*MIB } }
}

impl Graphics {
    fn prune(&mut self) {
        *self.layout.get_mut().unwrap() = None;
        if self.sources.iter().all(|s| s.id != 0) { return; }
        let placed = self.placed_keys();
        self.sources.retain(|source| source.id != 0 || placed.contains(&source.key));
    }

    fn placed_keys(&self) -> std::collections::HashSet<u64> {
        self.screens.iter().flat_map(|s| s.placements.iter().map(|p| p.key)).collect()
    }

    fn remove(&mut self, key: u64) {
        *self.layout.get_mut().unwrap() = None;
        for screen in &mut self.screens { screen.edit().retain(|p| p.key != key); }
        self.sources.retain(|s| s.key != key);
    }

    fn usage(&self) -> usize {
        self.sources.iter().map(Source::usage).sum::<usize>() +
            self.screens.iter().flat_map(|s| &s.placements).map(Placement::usage).sum::<usize>()
    }

    pub(crate) fn invalidate_decode(&mut self) {
        *self.layout.get_mut().unwrap() = None;
        self.generation = NEXT_TEXTURE.fetch_add(1,Ordering::Relaxed);
    }

    pub(crate) fn reset(&mut self) {
        self.invalidate_decode();
        self.screens = Default::default();
        self.sources.clear();
        self.drop_earlier_upload();
    }

    pub(crate) fn drop_earlier_upload(&mut self) {
        if !self.begun_after_held_text { self.partial = None; }
    }

    pub(crate) fn clear(&mut self, alt: bool) { self.screens[usize::from(alt)] = Screen::default(); self.prune(); }
    pub(crate) fn on_screen(&self, alt: bool) -> Vec<(u64, u32, i32, usize)> {
        self.screens[usize::from(alt)].placements.iter().filter(|p| p.row + p.cells[1] as i32 > 0).map(|p| (p.key,p.placement,p.row,p.remaining)).collect()
    }

    pub(crate) fn placed(&self, alt: bool) -> bool { !self.screens[usize::from(alt)].placements.is_empty() }

    pub(crate) fn shift(&mut self, alt: bool, range: std::ops::Range<i32>, delta: i32, history: usize) {
        let screen = &mut self.screens[usize::from(alt)];
        if screen.placements.is_empty() { return; }
        let top = if range.start == 0 && delta < 0 && !alt { -(history as i32) } else { range.start };
        let old = screen.placements.len();
        screen.edit().retain_mut(|p| {
            if (range.contains(&p.row) || (p.row < 0 && range.start == 0 && delta < 0 && !alt)) && delta != 0 {
                p.row += delta;
                p.row < range.end && (p.row >= top || range.start == 0 && !alt && p.row + p.cells[1] as i32 > top)
            } else { true }
        });
        if old != screen.placements.len() { self.prune(); }
    }

    pub(crate) fn overwrite(&mut self, alt: bool, row: i32, col: usize, width: usize) {
        if self.screens[usize::from(alt)].overwrite(row,col,width) { self.prune(); }
    }

    pub(crate) fn erase_rows(&mut self, alt: bool, rows: std::ops::Range<i32>, columns: usize) {
        if rows.is_empty() || !self.placed(alt) { return; }
        let places = self.screens[usize::from(alt)].edit();
        let before = places.len();
        places.retain_mut(|p| {
            if p.persistent { return true; }
            let bottom = p.row + p.cells[1] as i32;
            if rows.start <= p.row && bottom <= rows.end && p.column + p.cells[0] <= columns { return false; }
            for row in rows.start.max(p.row)..rows.end.min(bottom) { p.overwrite(row, 0..columns); }
            p.remaining > 0
        });
        if places.len() < before { self.prune(); }
    }

    pub(crate) fn keep_rows(&mut self, alt: bool, rows: std::ops::Range<i32>) {
        self.invalidate_decode();
        self.screens[usize::from(alt)].edit().retain_mut(|p| {
            if !rows.contains(&p.row) { return false; }
            p.row -= rows.start;
            true
        });
        self.prune();
    }

    pub(crate) fn retain_history(&mut self, lines: usize) {
        self.screens[0].edit().retain(|p| i64::from(p.row) + p.cells[1] as i64 > -(lines.min(i32::MAX as usize) as i64));
        self.prune();
    }

    pub(crate) fn anchor_resize(&self, marks: &mut crate::command_marks::Marks, history: usize) -> Vec<i32> {
        self.screens[0].placements.iter().enumerate().map(|(index, p)| {
            let row = p.row.max(-(history as i32));
            marks.anchor_match((1 << 63) | index as u64,row);
            row - p.row
        }).collect()
    }

    pub(crate) fn finish_resize(&mut self, marks: &mut crate::command_marks::Marks, rows: usize, hidden: &[i32]) {
        let mut index = 0u64;
        self.screens[0].edit().retain_mut(|p| {
            let id = (1 << 63) | index;
            let above = hidden[index as usize];
            index += 1;
            let row = marks.match_row(id);
            marks.remove_match(id);
            if let Some(row) = row { p.row = row - above; true } else { false }
        });
        self.screens[1].edit().retain(|p| p.row < rows as i32);
        self.prune();
    }

    fn make_room(&mut self, screen: usize, incoming: Option<&Source>, target: u64, bytes: usize, places: usize) -> Result<(), &'static str> {
        let old = incoming.filter(|s| s.id != 0).and_then(|s| self.sources.iter().find(|other| other.id == s.id)).map(|s| s.key);
        let mut usage = self.usage() + bytes;
        let mut count = self.sources.len() + usize::from(incoming.is_some());
        let mut remaining = places;
        let mut evict = 0;
        for src in self.sources.iter().filter(|s| Some(s.key) == old).chain(self.sources.iter().filter(|s| Some(s.key) != old)) {
            if Some(src.key) != old && count <= MAX_SOURCES && usage <= self.cap { break; }
            if src.key == target { return Err("ENOMEM:image limit"); }
            if Some(src.key) != old { evict += 1; }
            count -= 1;
            usage -= src.usage();
            for (i,s) in self.screens.iter().enumerate() {
                for p in s.placements.iter().filter(|p| p.key == src.key) {
                    usage -= p.usage();
                    if screen == i { remaining -= 1; }
                }
            }
        }
        if usage > self.cap { return Err("ENOMEM:image limit"); }
        if remaining > MAX_PLACEMENTS { return Err("ENOMEM:placement limit"); }
        if let Some(key) = old { self.remove(key); }
        for _ in 0..evict { self.remove(self.sources[0].key); }
        Ok(())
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

pub(crate) struct Reply {
    name: char,
    id: u32,
    placement: u32,
    errors_only: bool,
}

impl Reply {
    fn requested(f: &Fields) -> Option<Self> {
        let quiet = n(f,"q");
        if quiet >= 2 { return None; }
        let (name,id) = if f.contains_key("i") { ('i',n(f,"i")) }
            else if let Some(number) = f.get("I").and_then(|v| v.parse().ok()) { ('I',number) }
            else if value(f,"a","t") == "q" { ('i',0) }
            else { return None };
        Some(Self { name, id, placement: n(f,"p"), errors_only: quiet == 1 })
    }

    fn send(self, term: &Terminal, result: Result<(), &'static str>) {
        if result.is_ok() && self.errors_only { return; }
        let placement = if self.placement == 0 { String::new() } else { format!(",p={}",self.placement) };
        term.reply_image(format!("\x1b_G{}={}{placement};{}\x1b\\",self.name,self.id,result.err().unwrap_or("OK")));
    }
}

enum Protocol { Sixel(bool), Inline(Fields), Apc(Fields) }

pub type FileReader = fn(&std::path::Path, bool, usize) -> std::io::Result<Vec<u8>>;

pub(crate) struct ImageJob {
    reader: Option<crate::image_file::Request>,
    protocol: Protocol,
    data: Vec<u8>,
    start: usize,
    point: crate::Point,
    screen: Option<usize>,
    generation: u64,
    saved: bool,
    seq: u64,
    publications: u64,
}

#[derive(Default)]
pub(crate) enum DecodeMode { #[default] Immediate, Defer, Pending(Box<ImageJob>) }

type Decoded = (ImageJob, Result<Bitmap, &'static str>);

pub(crate) enum Command {
    Image(Decoded),
    Query(u8),
    Failed(Reply, &'static str),
}

impl Command {
    pub(crate) fn usage(&self) -> usize {
        let mut bytes = std::mem::size_of::<(usize, Self)>();
        if let Self::Image((job, result)) = self {
            if let Ok(bitmap) = result { bytes += bitmap.rgba.capacity(); }
            if let Protocol::Apc(f) | Protocol::Inline(f) = &job.protocol {
                bytes += f.capacity() * std::mem::size_of::<(String, String)>();
                bytes += f.iter().map(|(key,value)| key.capacity() + value.capacity()).sum::<usize>();
            }
        }
        bytes
    }

    pub(crate) fn apply(self, t: &mut Terminal, seq: u64) {
        match self {
            Self::Query(kind) => t.image_query(kind),
            Self::Failed(reply, error) => reply.send(t, Err(error)),
            Self::Image((mut job, result)) => {
                if job.screen.is_none() { job.point = t.term.grid().cursor.point; }
                job.seq = seq;
                t.finish_image(job, result);
            }
        }
    }
}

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
        "24" | "32" => bitmap::raw([n(f,"s"),n(f,"v")],data,value(f,"f","32") == "32",cancel),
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

#[derive(Clone,Copy)]
struct Geometry {
    source: usize,
    row: i32,
    column: usize,
    pixels: [u32;2],
    region: Region,
}

struct ImageLayout {
    seq: u64,
    offset: usize,
    cell: [u32;2],
    screen: usize,
    images: std::sync::Arc<Vec<Geometry>>,
    visible: [u64;MAX_SOURCES/64],
}

impl ImageLayout {
    fn new(t: &Terminal, mut images: Vec<Geometry>) -> Self {
        images.sort_by_key(|image| image.region.z);
        let mut visible = [0;MAX_SOURCES/64];
        for image in &images { visible[image.source/64] |= 1u64 << (image.source%64); }
        Self { seq:t.seq,screen:t.image_screen(),offset:t.display_offset(),cell:t.cell_px(),images:std::sync::Arc::new(images),visible }
    }

    fn current(&self, t: &Terminal) -> bool {
        self.seq == t.seq && self.screen == t.image_screen() && self.offset == t.display_offset() && self.cell == t.cell_px()
    }
}

pub type VisibleImage<'a> = PlacedImage<&'a Bitmap>;
pub type ImageSnapshot = PlacedImage<std::sync::Arc<Bitmap>>;

pub struct PlacedImage<B> {
    pub uv: [f32;4], pub offset: [u32;2], pub z: i32,
    pub key: u64, pub row: i32, pub column: usize, pub pixels: [u32;2], pub bitmap: B,
}

impl Terminal {
    pub fn configure_images(&mut self, enabled: bool, mib: usize) {
        *self.graphics.layout.get_mut().unwrap() = None;
        let old = self.graphics.cap;
        self.graphics.cap = if enabled { mib.min(4096).saturating_mul(MIB) } else { 0 };
        if self.graphics.cap < old {
            self.batch.discard_images();
            self.graphics_stream.discard_payload();
            self.graphics.partial = None;
        }
        if self.graphics.cap == 0 {
            self.graphics.reset();
        }
        self.graphics.trim();
    }

    pub fn animate_images(&mut self, now: std::time::Instant) -> Option<std::time::Instant> {
        if self.graphics.sources.is_empty() { return None; }
        let visible = self.graphics.layout.lock().unwrap().as_ref().filter(|l| l.current(self)).map(|l| l.visible);
        if let Some(visible) = visible {
            return self.graphics.sources.iter_mut().enumerate().filter_map(|(i,s)| s.animation.tick(visible[i/64] & (1u64 << (i%64)) != 0,now)).min();
        }
        *self.graphics.layout.get_mut().unwrap() = None;
        let mut hidden: std::collections::HashSet<_> = self.graphics.sources.iter().enumerate().filter(|(_,s)| s.animation.running()).map(|(i,_)| i).collect();
        if hidden.is_empty() { return None; }
        let mut images = Vec::new();
        let mut complete = true;
        self.visit_images(|image| {
            hidden.remove(&image.source);
            if hidden.is_empty() && images.is_empty() {
                complete = false;
                return false;
            }
            images.push(image);
            true
        });
        if complete {
            let layout = ImageLayout::new(self,images);
            *self.graphics.layout.get_mut().unwrap() = Some(layout);
        }
        self.graphics.sources.iter_mut().enumerate().filter_map(|(i,s)| s.animation.tick(!hidden.contains(&i), now)).min()
    }

    pub fn image_memory(&self) -> usize { self.graphics.usage() }

    fn image_screen(&self) -> usize { usize::from(self.mode().contains(TermMode::ALT_SCREEN)) }

    pub fn visible_images(&self) -> impl Iterator<Item=VisibleImage<'_>> {
        self.image_placements(|frame| frame.bitmap.as_ref())
    }

    pub fn visible_image_snapshot(&self) -> Vec<ImageSnapshot> {
        self.image_placements(|frame| frame.bitmap.clone()).collect()
    }

    fn image_placements<'a,B: 'a>(&'a self, pixels: impl Fn(&'a crate::image_animation::Frame) -> B + 'a) -> impl Iterator<Item=PlacedImage<B>> + 'a {
        let images = if self.graphics.sources.is_empty() { None } else {
            let mut slot = self.graphics.layout.lock().unwrap();
            if let Some(layout) = slot.as_ref().filter(|layout| layout.current(self)) {
                let images = layout.images.clone();
                if images.capacity() > 8192 { *slot = None; }
                Some(images)
            } else {
                let mut images = Vec::new();
                self.visit_images(|image| { images.push(image); true });
                let layout = ImageLayout::new(self,images);
                let images = layout.images.clone();
                *slot = (images.capacity() <= 8192).then_some(layout);
                Some(images)
            }
        };
        images.into_iter().flat_map(|images| (0..images.len()).map(move |i| images[i])).map(move |g| {
            let frame = self.graphics.sources[g.source].animation.frame();
            PlacedImage { key: frame.key, row: g.row, column: g.column, pixels: g.pixels, bitmap: pixels(frame), uv: g.region.uv, z: g.region.z, offset: g.region.offset }
        })
    }

    fn visit_images(&self, mut visit: impl FnMut(Geometry) -> bool) {
        let screen = &self.graphics.screens[self.image_screen()];
        let offset = self.display_offset() as i32;
        let sources: HashMap<_,_> = if screen.placements.is_empty() { HashMap::new() } else { self.graphics.sources.iter().enumerate().map(|(i,s)| (s.key,i)).collect() };
        for p in &screen.placements {
            let row = p.row + offset;
            if row >= self.size.rows as i32 || row + p.cells[1] as i32 <= 0 { continue; }
            let Some(source) = sources.get(&p.key) else { continue };
            if !visit(Geometry { source: *source, row, column: p.column, pixels: p.pixels, region: p.region }) { return; }
        }
        if self.graphics.sources.iter().any(|source| !source.virtuals.is_empty()) {
            let virtuals: HashMap<_,_> = self.graphics.sources.iter().enumerate().filter(|(_,s)| !s.virtuals.is_empty()).map(|(i,s)| (s.id,(i,s))).collect();
            let cell = self.cell_px();
            for row in 0..self.size.rows {
                let mut previous = None;
                let mut done = false;
                self.visible_row_with_selection(row, None, |v| {
                    if done { return; }
                    #[cfg(test)]
                    VISITED_TILES.with(|count| count.set(count.get()+1));
                    previous = crate::image_placeholder::decode(v.cell, previous);
                    let Some(tile) = previous else { return };
                    let Some(&(index,source)) = virtuals.get(&tile.id) else { return };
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
                    done = !visit(Geometry { source: index, row: row as i32, column: v.col, pixels, region: Region { uv, z: proto.region.z, offset } });
                });
                if done { return; }
            }
        }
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

    fn store_bitmap(&mut self, source: Source, placement: Option<Placement>) -> Result<(), &'static str> {
        let i = self.image_screen();
        let places = self.graphics.screens[i].placements.len() + usize::from(placement.is_some());
        self.graphics.make_room(i,Some(&source),source.key,source.usage()+placement.as_ref().map_or(0,Placement::usage),places)?;
        self.graphics.sources.push_back(source);
        if let Some(p) = placement { self.graphics.screens[i].edit().push(p); }
        Ok(())
    }

    fn advance_image(&mut self, rows: usize, column: usize, saved: bool, seq: u64) {
        if seq == self.output_seq {
            self.search_candidates = None;
            if let Some(search) = &mut self.search { search.dirty = true; }
            self.output_seq = self.output_seq.wrapping_add(1);
        }
        let lines = rows.min(self.options.scrollback.saturating_add(self.size.rows).saturating_add(1));
        self.dispatch(&[], saved, seq, false, Some((lines, column)));
    }

    pub fn feed_shared(shared: &crate::FairMutex<Self>, bytes: &[u8], diagnostic: impl FnMut(&[u8],Vec<u8>)) {
        Self::feed_shared_pending(shared, bytes, diagnostic);
    }

    pub(crate) fn feed_shared_pending(shared: &crate::FairMutex<Self>, bytes: &[u8], diagnostic: impl FnMut(&[u8],Vec<u8>)) -> bool {
        Self::feed_shared_with(shared,bytes,diagnostic,|job| {
            let decoder = shared.lock().graphics.decoder.clone();
            decoder.submit(move |cancel| job.decode(cancel)).wait(std::time::Duration::from_secs(2))
        })
    }

    fn feed_shared_with(shared: &crate::FairMutex<Self>, bytes: &[u8], diagnostic: impl FnMut(&[u8],Vec<u8>), decode: impl FnMut(ImageJob) -> Option<Decoded>) -> bool {
        Self::feed_shared_timed(shared,bytes,diagnostic,decode,std::time::Instant::now)
    }

    fn feed_shared_timed(shared: &crate::FairMutex<Self>, mut bytes: &[u8], mut diagnostic: impl FnMut(&[u8],Vec<u8>), mut decode: impl FnMut(ImageJob) -> Option<Decoded>, clock: impl Fn() -> std::time::Instant) -> bool {
        let mut arm = false;
        use std::borrow::Cow;
        let input = bytes;
        let mut owner = None;
        let mut cleaned = None;
        let mut tail = Vec::new();
        while !bytes.is_empty() {
            let pending = Self::with_archive_batch(shared, |terminal| {
                let session = owner.get_or_insert_with(|| terminal.listener.replaying.clone());
                if !std::sync::Arc::ptr_eq(session,&terminal.listener.replaying) {
                    bytes = &[];
                    return None;
                }
                let len = terminal.archive.batch_len(bytes,terminal.size);
                let len = crate::osc::repeat_batch(&bytes[..len],terminal.size,terminal.clusters.enabled());
                let continued = terminal.envelope.active() || terminal.envelope.escape_pending() || terminal.sniffer.in_osc();
                let end = terminal.graphics_stream.next_image_boundary(&bytes[..len],continued);
                terminal.image_decode = DecodeMode::Defer;
                let clean = terminal.feed_timed(&bytes[..end], false, &clock);
                arm = !terminal.sync_watched && terminal.sync_deadline().is_some();
                tail = terminal.protected_output.as_ref().map_or_else(Vec::new, |p| p.pending());
                match (&mut cleaned,clean) {
                    (slot @ None,part) => *slot = Some(part),
                    (Some(Cow::Borrowed(prefix)),Cow::Borrowed(part)) if std::ptr::eq(part,&bytes[..end]) && std::ptr::eq(*prefix,&input[..prefix.len()]) => *prefix = &input[..prefix.len()+end],
                    (Some(output),part) => output.to_mut().extend_from_slice(&part),
                }
                bytes = &bytes[end..];
                let DecodeMode::Pending(job) = std::mem::take(&mut terminal.image_decode) else { return None };
                Some((job,terminal.listener.replaying.clone()))
            });
            let Some((job,session)) = pending else { continue };
            let reply = match &job.protocol {
                Protocol::Apc(f) if !job.saved && !session.load(Ordering::Relaxed) => Reply::requested(f),
                _ => None,
            };
            let saved = job.saved;
            let decoded = decode(*job);
            Self::with_archive_batch(shared, |terminal| {
                if !std::sync::Arc::ptr_eq(&session, &terminal.listener.replaying) { bytes = &[]; return; }
                let error = match decoded {
                    Some((job,result)) if terminal.graphics.cap > 0 && job.screen.is_none_or(|screen| terminal.image_screen() == screen)
                        && terminal.graphics.generation == job.generation && terminal.output_seq.wrapping_sub(job.seq) == terminal.publications.wrapping_sub(job.publications) => {
                        terminal.ordered_image(Command::Image((job,result)), saved, terminal.output_seq);
                        terminal.marks.extend_input(&terminal.term);
                        terminal.bump();
                        return;
                    }
                    Some(_) => "EAGAIN:image state changed",
                    None => "ETIMEDOUT:image decoding timed out",
                };
                if let Some(reply) = reply { terminal.ordered_image(Command::Failed(reply,error), saved, terminal.output_seq); }
            });
        }
        if let Some(clean) = cleaned { diagnostic(&clean,tail); }
        arm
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
                let continued = prefix.len() > 3;
                let (header,start) = if continued {
                    (prefix[3..].strip_suffix(b";").unwrap_or(&prefix[3..]),0)
                } else {
                    let mid = data.iter().position(|&b| b == b';').unwrap_or(data.len());
                    (&data[..mid],(mid+1).min(data.len()))
                };
                let Some(mut f) = fields(header,',') else { self.graphics.partial = None; return };
                let more = n(&f,"m") == 1;
                let earlier = self.graphics.partial.take();
                let held = if earlier.is_some() { self.graphics.begun_after_held_text } else { self.sync_deadline().is_some() };
                if let Some((original,_)) = earlier { f = original; }
                if more {
                    self.graphics.begun_after_held_text = held;
                    data.drain(..start);
                    self.graphics.partial = Some((f,data));
                    return;
                }
                (Protocol::Apc(f),start)
            }
        };
        let immediate = matches!(&protocol,Protocol::Apc(f) if matches!(value(f,"a","t"), "p"|"d"|"a"|"c"));
        let file = matches!(&protocol, Protocol::Apc(f) if matches!(value(f, "t", "d"), "f" | "t"));
        let pending_policy = self.batch.pending_file_policy && self.image_file_transfer == crate::ImageFileTransfer::LocalProgramsOnly;
        let reader = if file && !pending_policy && !saved && !self.listener.replaying.load(Ordering::Relaxed) && matches!(self.image_decode,DecodeMode::Defer) { self.image_file_request() } else { None };
        if immediate { data = Vec::new(); }
        let screen = self.sync_deadline().is_none().then(|| self.image_screen());
        let job = ImageJob { generation:self.graphics.generation,reader,protocol,data,start,saved,seq,publications:self.publications,point:self.term.grid().cursor.point,screen };
        if immediate { self.ordered_image(Command::Image((job,Err("EINVAL:no payload"))), saved, seq); }
        else if matches!(self.image_decode,DecodeMode::Defer) { self.image_decode = DecodeMode::Pending(Box::new(job)); }
        else { self.ordered_image(Command::Image(job.decode(&AtomicBool::new(false))), saved, seq); }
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
                let result = self.apply_apc(&f,result,point,saved,seq);
                if let Some(reply) = Reply::requested(&f) { reply.send(self,result); }
                return;
            }
        };
        let Ok(bitmap) = result else { return };
        let pixels = scaled(bitmap.source_size,requested,preserve);
        let source = Source::new(0,bitmap);
        if let Some(p) = Placement::new(source.key,0,pixels,point,None,self.cell_px(),true) {
            let rows = p.cells[1];
            if self.store_bitmap(source,Some(p)).is_ok() { self.advance_image(rows,0,saved,seq); }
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
            screen.edit().retain(|p| {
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
        let incoming = if action == "p" { None } else {
            if action == "q" { return bitmap.map(|_| ()); }
            let source = Source::new(id, bitmap?);
            if action != "T" { return self.store_bitmap(source, None); }
            Some(source)
        };
        let src = incoming.as_ref().or_else(|| self.graphics.sources.iter().rev().find(|s| s.id == id)).ok_or("ENOENT:image not found")?;
        let key = src.key;
        let cell = self.cell_px();
        let (region, pixels) = placement_geometry(f, src.animation.root().source_size, cell)?;
        if n(f,"U") == 1 {
            let proto = Prototype { placement, region, pixels };
            if let Some(mut source) = incoming {
                source.virtuals = vec![proto];
                return self.store_bitmap(source, None);
            }
            if let Some(index) = src.virtuals.iter().position(|v| v.placement == placement) {
                self.graphics.sources.iter_mut().find(|s| s.key == key).unwrap().virtuals[index] = proto;
                return Ok(());
            }
            if src.virtuals.len() >= MAX_VIRTUALS { return Err("ENOMEM:placement limit"); }
            if src.virtuals.len() == src.virtuals.capacity() {
                let mut next = src.virtuals.clone();
                next.push(proto);
                let bytes = (next.capacity() - src.virtuals.capacity()) * std::mem::size_of::<Prototype>();
                self.graphics.make_room(i,None,key,bytes,self.graphics.screens[i].placements.len())?;
                self.graphics.sources.iter_mut().find(|s| s.key == key).unwrap().virtuals = next;
            } else {
                self.graphics.sources.iter_mut().find(|s| s.key == key).unwrap().virtuals.push(proto);
            }
            return Ok(());
        }
        let advance = n(f,"C") != 1;
        let p = Placement::new(key,placement,pixels,point,Some(region),cell,advance).ok_or("EINVAL:invalid placement")?;
        let cells = p.cells;
        if let Some(source) = incoming {
            self.store_bitmap(source, Some(p))?;
        } else {
            let places = &self.graphics.screens[i].placements;
            let old = places.iter().find(|p| placement != 0 && p.key == key && p.placement == placement);
            let bytes = p.usage().saturating_sub(old.map_or(0,Placement::usage));
            self.graphics.make_room(i,None,key,bytes,places.len()+usize::from(old.is_none()))?;
            let places = self.graphics.screens[i].edit();
            if placement != 0 { places.retain(|p| p.key != key || p.placement != placement); }
            places.push(p);
        }
        if advance { self.advance_image(cells[1]-1,(point.column.0 + cells[0]).min(self.size.cols-1),saved,seq); }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../test/graphics.rs"]
pub(crate) mod tests;
