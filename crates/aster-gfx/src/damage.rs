use crate::render::{Color, DrawList, Instance};
use std::ops::Range;

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Bounds { pub x: i32, pub y: i32, pub right: i32, pub bottom: i32 }

impl Bounds {
    fn union(self, b: Self) -> Self {
        Self { x: self.x.min(b.x), y: self.y.min(b.y), right: self.right.max(b.right), bottom: self.bottom.max(b.bottom) }
    }
    fn touches(self,b: Self) -> bool { self.x <= b.right && self.right >= b.x && self.y <= b.bottom && self.bottom >= b.y }
}

fn add(rects: &mut Vec<Bounds>, mut rect: Bounds) {
    let mut i = 0;
    while i < rects.len() {
        if rect.touches(rects[i]) { rect = rect.union(rects.swap_remove(i)); i = 0; } else { i += 1; }
    }
    rects.push(rect);
}

#[derive(Default)]
pub struct Frames {
    #[cfg(test)]
    copied: usize,
    small_frames: u8,
    previous: Vec<Instance>,
    terminals: Vec<Range<usize>>,
    clear: Option<Color>,
}

impl Frames {
    fn same_chrome(&self, list: &DrawList) -> bool {
        let (mut old,mut new) = (0,0);
        for (prev,next) in self.terminals.iter().zip(&list.terminals) {
            if self.previous[old..prev.start] != list.instances[new..next.start] { return false; }
            old = prev.end;
            new = next.end;
        }
        self.previous[old..] == list.instances[new..]
    }

    pub fn changes(&mut self, list: &DrawList, size: (u32,u32)) -> Vec<Bounds> {
        let partial = !list.full_damage && self.clear == Some(list.clear) && self.terminals.len() == list.terminals.len() && !list.terminals.is_empty() && self.same_chrome(list);
        let patch = partial && self.terminals == list.terminals && self.previous.len() == list.instances.len();
        #[cfg(test)]
        { self.copied = 0; }
        let mut rects: Vec<Bounds> = Vec::new();
        if partial {
            for (prev,next) in self.terminals.iter().zip(&list.terminals) {
                let a = &self.previous[prev.clone()];
                let b = &list.instances[next.clone()];
                let head = a.iter().zip(b).take_while(|(a,b)| a == b).count();
                let (a,b) = (&a[head..],&b[head..]);
                let tail = a.iter().rev().zip(b.iter().rev()).take_while(|(a,b)| a == b).count();
                let (a,b) = (&a[..a.len()-tail],&b[..b.len()-tail]);
                let mut bounded = rects.len() > 8;
                let mut include = |i: &Instance| {
                    let [x,y,w,h] = i.rect;
                    let r = Bounds { x: (x.floor() as i32).max(0), y: (y.floor() as i32).max(0), right: ((x+w).ceil() as i32).min(size.0 as i32), bottom: ((y+h).ceil() as i32).min(size.1 as i32) };
                    if r.x < r.right && r.y < r.bottom {
                        if bounded { rects[0] = rects[0].union(r); }
                        else { add(&mut rects,r); if rects.len() > 8 { rects = rects.drain(..).reduce(Bounds::union).into_iter().collect(); bounded = true; } }
                    }
                };
                if a.len() == b.len() {
                    for (left,right) in a.iter().zip(b) { if left != right { include(left); include(right); } }
                } else { for i in a.iter().chain(b) { include(i); } }
                if patch && !b.is_empty() {
                    let start = prev.start + head;
                    self.previous[start..start+b.len()].copy_from_slice(b);
                    #[cfg(test)]
                    { self.copied += b.len(); }
                }
            }
            if rects.len() > 8 { rects = rects.into_iter().reduce(Bounds::union).into_iter().collect(); }
        }
        if !patch {
            #[cfg(test)]
            { self.copied += list.instances.len(); }
            self.previous.clone_from(&list.instances);
            self.terminals.clone_from(&list.terminals);
        }
        crate::render::trim_instances(&mut self.previous,&mut self.small_frames);
        self.clear = Some(list.clear);
        rects
    }
}

#[cfg(test)]
#[path = "../test/damage.rs"]
mod tests;
