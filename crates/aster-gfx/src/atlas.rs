use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

struct Shelf {
    y: u32,
    h: u32,
    x: u32,
    last_used: u64,
}

pub struct Atlas {
    size: u32,
    shelves: Vec<Shelf>,
    fits: [(u32,u32);64],
    frame: u64,
    generation: u64,
}

const PAD: u32 = 1;
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

impl Atlas {
    pub fn new(size: u32) -> Self {
        Self { size, shelves: Vec::new(), fits: [(0,0);64], frame: 0, generation: NEXT_GENERATION.fetch_add(1, Ordering::Relaxed) }
    }

    pub fn size(&self) -> u32 {
        self.size
    }

    pub fn clear(&mut self) {
        self.shelves.clear();
        self.fits.fill((0,0));
        self.generation = NEXT_GENERATION.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) fn invalidate_generation(&mut self) { self.generation = NEXT_GENERATION.fetch_add(1, Ordering::Relaxed); }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn begin_frame(&mut self) {
        self.frame += 1;
    }

    pub(crate) fn frame(&self) -> u64 {
        self.frame
    }

    pub(crate) fn touch(&mut self, slot: Slot) {
        let i = self.shelves.binary_search_by_key(&slot.y, |s| s.y).expect("resident atlas shelf");
        self.shelves[i].last_used = self.frame;
    }

    pub(crate) fn retain_row(&mut self, y: u32) {
        let end = self.shelves.partition_point(|s| s.y <= y);
        if let Some(shelf) = self.shelves[..end].last_mut().filter(|s| y - s.y < s.h) {
            shelf.last_used = self.frame;
        }
    }

    pub fn alloc(&mut self, w: u32, h: u32) -> Option<Slot> {
        let (pw, ph) = (w.checked_add(PAD)?, h.checked_add(PAD)?);
        if pw > self.size || ph > self.size {
            return None;
        }
        let cached = self.fits.get(ph as usize).and_then(|&(index,min)| {
            (min != 0 && pw >= min && self.size - self.shelves[index as usize].x >= pw).then_some(index as usize)
        });
        let fit = cached.or_else(|| self.best_shelf(pw,ph));
        let i = fit.filter(|&i| self.shelves[i].h <= ph.saturating_add(ph / 4 + 1))
            .or_else(|| self.insert_shelf(ph)).or(fit)?;
        let shelf = &mut self.shelves[i];
        let slot = Slot { x: shelf.x, y: shelf.y, w, h };
        shelf.x += pw;
        shelf.last_used = self.frame;
        Some(slot)
    }

    fn best_shelf(&mut self, pw: u32, ph: u32) -> Option<usize> {
        let mut fit = None;
        let mut skipped = 0;
        for (i,s) in self.shelves.iter().enumerate() {
            if s.h < ph || fit.is_some_and(|(_,h)| s.h >= h) { continue; }
            let room = self.size - s.x;
            if room < pw {
                skipped = skipped.max(room);
            } else {
                fit = Some((i,s.h));
                if s.h == ph { break; }
            }
        }
        let (index,_) = fit?;
        if let Some(slot) = self.fits.get_mut(ph as usize) { *slot = (index as u32,skipped+1); }
        Some(index)
    }

    fn insert_shelf(&mut self, h: u32) -> Option<usize> {
        let mut y = 0;
        let mut index = self.shelves.len();
        for (i, s) in self.shelves.iter().enumerate() {
            if s.y - y >= h {
                index = i;
                break;
            }
            y = s.y + s.h;
        }
        if self.size - y < h {
            return None;
        }
        self.fits.fill((0,0));
        self.shelves.insert(index, Shelf { y, h, x: 0, last_used: self.frame });
        Some(index)
    }

    pub(crate) fn image_target(&self, w: u32, h: u32) -> Option<(u32,u32)> {
        Self::scaled(w,h,self.size,self.size - self.size/32)
    }

    fn scaled(w: u32, h: u32, width: u32, height: u32) -> Option<(u32,u32)> {
        let max_h = height.saturating_sub(PAD).min(h);
        let max_w = width.saturating_sub(PAD).min(w);
        if max_h == 0 || max_w == 0 { return None; }
        let scaled = |a: u32,b: u32,c: u32| ((u64::from(a)*u64::from(b) + u64::from(c)/2)/u64::from(c)).max(1) as u32;
        if u64::from(w)*u64::from(max_h) > u64::from(h)*u64::from(max_w) {
            Some((max_w,scaled(h,max_w,w)))
        } else {
            Some((scaled(w,max_h,h),max_h))
        }
    }

    pub(crate) fn fit_image(&self, w: u32, h: u32) -> Option<(u32,u32)> {
        let reserve = self.size/32;
        if reserve == 0 { return self.image_target(w,h); }
        let mut start = 0;
        let mut band = 0;
        let mut other = 0;
        let mut best = None;
        for shelf in self.shelves.iter().filter(|s| s.last_used == self.frame) {
            let gap = shelf.y - start;
            other = other.max(band.min(gap));
            band = band.max(gap);
            start = shelf.y + shelf.h;
            best = best.max(Self::scaled(w,h,self.size-shelf.x,shelf.h));
        }
        let gap = self.size - start;
        other = other.max(band.min(gap));
        band = band.max(gap);
        let keep = if other >= reserve { 0 } else if band <= reserve {
            (band/2).max(9).min(band.saturating_sub(PAD+1))
        } else { reserve };
        best.max(Self::scaled(w,h,self.size,band-keep))
    }

    pub(crate) fn can_fit(&self, w: u32, h: u32) -> bool {
        self.size.checked_sub(PAD).is_some_and(|max| w <= max && h <= max)
    }

    pub(crate) fn evict(&mut self, w: u32, h: u32) -> Option<Slot> {
        if !self.can_fit(w, h) {
            return None;
        }
        let mut best = None;
        let mut start_y = 0;
        for (i, first) in self.shelves.iter().enumerate() {
            let mut newest = 0;
            for (j, shelf) in self.shelves.iter().enumerate().skip(i) {
                if shelf.last_used == self.frame {
                    break;
                }
                newest = newest.max(shelf.last_used);
                let end_y = self.shelves.get(j + 1).map_or(self.size, |next| next.y);
                if end_y - start_y >= h + PAD {
                    let candidate = (newest, j - i + 1, i);
                    if best.is_none_or(|old| candidate < old) {
                        best = Some(candidate);
                    }
                    break;
                }
            }
            start_y = first.y + first.h;
        }
        let (_, count, i) = best?;
        let y = self.shelves[i].y;
        let last = &self.shelves[i + count - 1];
        let area = Slot { x: 0, y, w: self.size, h: last.y + last.h - y };
        self.shelves.drain(i..i + count);
        self.fits.fill((0,0));
        self.invalidate_generation();
        Some(area)
    }
}

#[cfg(test)]
#[path = "../test/atlas.rs"]
mod tests;
