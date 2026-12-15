use crate::bitmap::Bitmap;
use crate::graphics::{n, Fields};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(crate) struct Frame {
    pub key: u64,
    pub bitmap: Arc<Bitmap>,
    gap: Duration,
}

const FRAME_BYTES: usize = std::mem::size_of::<Frame>() + std::mem::size_of::<Bitmap>() + 2 * std::mem::size_of::<usize>();

pub(crate) struct Animation {
    frames: Vec<Frame>,
    current: usize,
    play: u32,
    loops: u32,
    next: Option<Instant>,
}

type Result<T> = std::result::Result<T, &'static str>;

impl Animation {
    pub fn new(key: u64, bitmap: Bitmap) -> Self {
        Self { frames: vec![Frame { key, bitmap: Arc::new(bitmap), gap: Duration::ZERO }], current: 0, play: 1, loops: 1, next: None }
    }

    pub fn root(&self) -> &Bitmap { &self.frames[0].bitmap }
    pub fn frame(&self) -> &Frame { &self.frames[self.current] }
    pub fn running(&self) -> bool { self.play >= 2 && self.frames.len() > 1 }
    pub fn usage(&self) -> usize {
        self.frames.iter().map(|f| f.bitmap.rgba.capacity()).sum::<usize>() + self.frames.capacity() * FRAME_BYTES
    }

    fn index(&self, number: u32) -> Result<usize> {
        number.checked_sub(1).map(|i| i as usize).filter(|&i| i < self.frames.len()).ok_or("ENOENT:frame not found")
    }

    pub fn load(&mut self, f: &Fields, data: Bitmap, room: usize, key: u64) -> Result<()> {
        let edit = n(f,"r");
        let index = if edit == 0 { self.frames.len() } else { self.index(edit)? };
        let root = self.root();
        if index == self.frames.len() && (index >= 64 || root.rgba.len() + FRAME_BYTES > room) { return Err("ENOMEM:frame limit"); }
        let base = n(f,"c");
        let at = [n(f,"x"),n(f,"y")];
        let replace = n(f,"X") == 1;
        if edit != 0 && (base == 0 || base == edit) {
            let frame = &mut self.frames[index];
            composite(Arc::make_mut(&mut frame.bitmap), &data, at, [0,0], data.source_size, replace)?;
            frame.key = key;
            if let Some(gap) = gap(f) { frame.gap = gap; }
            return Ok(());
        }
        let mut bitmap = if base != 0 {
            self.frames[self.index(base)?].bitmap.as_ref().clone()
        } else {
            let [r,g,b,a] = n(f,"Y").to_be_bytes();
            let mul = |v| (u32::from(v) * u32::from(a) / 255) as u8;
            let color = [mul(r),mul(g),mul(b),a];
            Bitmap { source_size: root.source_size, size: root.size, rgba: color.repeat(root.rgba.len()/4) }
        };
        composite(&mut bitmap, &data, at, [0,0], data.source_size, replace)?;
        let gap = gap(f).unwrap_or_else(|| self.frames.get(index).map_or(Duration::from_millis(40), |frame| frame.gap));
        let frame = Frame { key, bitmap: Arc::new(bitmap), gap };
        if index == self.frames.len() { self.frames.reserve_exact(1); self.frames.push(frame); } else { self.frames[index] = frame; }
        Ok(())
    }

    pub fn compose(&mut self, f: &Fields, key: u64) -> Result<()> {
        let dest = self.index(n(f,"c"))?;
        let src = self.index(n(f,"r"))?;
        let snapshot;
        let (bitmap,data) = if src == dest {
            snapshot = self.frames[src].bitmap.clone();
            (&mut self.frames[dest].bitmap, &snapshot)
        } else if src < dest {
            let (left,right) = self.frames.split_at_mut(dest);
            (&mut right[0].bitmap, &left[src].bitmap)
        } else {
            let (left,right) = self.frames.split_at_mut(src);
            (&mut left[dest].bitmap, &right[0].bitmap)
        };
        let origin = [n(f,"X"), n(f,"Y")];
        let size = [n(f,"w"), n(f,"h")];
        let extent = std::array::from_fn(|i| if size[i] == 0 { data.source_size[i].saturating_sub(origin[i]) } else { size[i] });
        composite(Arc::make_mut(bitmap), data, [n(f,"x"), n(f,"y")], origin, extent, n(f,"C") == 1)?;
        self.frames[dest].key = key;
        Ok(())
    }

    pub fn control(&mut self, f: &Fields) -> Result<()> {
        let state = n(f,"s");
        if state > 3 { return Err("EINVAL:invalid animation state"); }
        let current = if n(f,"c") == 0 { self.current } else { self.index(n(f,"c"))? };
        let target = if n(f,"r") == 0 { current } else { self.index(n(f,"r"))? };
        self.current = current;
        if let Some(gap) = gap(f) { self.frames[target].gap = gap; }
        if state != 0 { self.play = state; }
        if n(f,"v") != 0 { self.loops = n(f,"v"); }
        self.next = None;
        Ok(())
    }

    pub fn tick(&mut self, visible: bool, now: Instant) -> Option<Instant> {
        if !visible || !self.running() { self.next = None; return None; }
        let mut due = self.next.unwrap_or(now + self.frame().gap);
        for _ in 0..self.frames.len() {
            if now < due { break; }
            if self.current + 1 == self.frames.len() {
                if self.play == 2 { self.next = None; return None; }
                if self.loops == 2 { self.play = 1; self.next = None; return None; }
                if self.loops > 2 { self.loops -= 1; }
            }
            self.current = (self.current + 1) % self.frames.len();
            due = now + self.frame().gap;
        }
        self.next = (due > now).then_some(due);
        self.next
    }
}

fn gap(f: &Fields) -> Option<Duration> {
    let ms = f.get("z")?.parse::<i32>().ok()?;
    (ms != 0).then(|| Duration::from_millis(ms.max(0) as u64))
}

fn composite(dest: &mut Bitmap, src: &Bitmap, at: [u32;2], origin: [u32;2], size: [u32;2], replace: bool) -> Result<()> {
    for axis in 0..2 {
        if size[axis] == 0 || at[axis].checked_add(size[axis]).is_none_or(|v| v > dest.source_size[axis])
            || origin[axis].checked_add(size[axis]).is_none_or(|v| v > src.source_size[axis]) { return Err("EINVAL:frame outside canvas"); }
    }
    let project = |value: u32, to: u32, from: u32| (u64::from(value)*u64::from(to)/u64::from(from)) as u32;
    let bounds = |axis| project(at[axis],dest.size[axis],dest.source_size[axis])..project(at[axis]+size[axis],dest.size[axis],dest.source_size[axis]);
    let (xs,ys) = (bounds(0), bounds(1));
    for y in ys.clone() {
        let sy = project(origin[1] + project(y-ys.start,size[1],ys.end-ys.start),src.size[1],src.source_size[1]);
        for x in xs.clone() {
            let sx = project(origin[0] + project(x-xs.start,size[0],xs.end-xs.start),src.size[0],src.source_size[0]);
            let i = ((y*dest.size[0]+x)*4) as usize;
            let j = ((sy*src.size[0]+sx)*4) as usize;
            let inv = 255-u16::from(src.rgba[j+3]);
            for k in 0..4 {
                dest.rgba[i+k] = if replace { src.rgba[j+k] } else { src.rgba[j+k].saturating_add(((u16::from(dest.rgba[i+k])*inv+127)/255) as u8) };
            }
        }
    }
    Ok(())
}
