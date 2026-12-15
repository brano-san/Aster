use aster_gfx::damage::{Bounds, Damage, Frames};
use aster_gfx::render::DrawList;

pub fn submit<E>(frames: &mut Frames, list: &DrawList, size: (u32,u32), force: bool, draw: impl FnOnce(&[Bounds]) -> Result<bool, E>) -> Result<(), E> {
    visit(frames, list, size, force, |dirty| match dirty {
        None => Ok(true),
        Some(dirty) => draw(dirty),
    })
}

pub fn visit<E>(frames: &mut Frames, list: &DrawList, size: (u32,u32), force: bool, update: impl FnOnce(Option<&[Bounds]>) -> Result<bool, E>) -> Result<(), E> {
    let frame = frames.prepare(list, size, force);
    let dirty = match frame.damage() {
        Damage::Unchanged => None,
        Damage::Full => Some(&[][..]),
        Damage::Partial(rects) => Some(rects.as_slice()),
    };
    if update(dirty)? { frame.presented(); }
    Ok(())
}

#[derive(Default)]
pub struct Schedule(std::cell::Cell<Option<std::time::Instant>>);

impl Schedule {
    pub fn request(&self, now: std::time::Instant) { self.0.set(Some(now)); }

    pub fn expose(&self, exposed: &std::cell::Cell<bool>) {
        self.0.set(None);
        exposed.set(true);
    }

    pub fn next(&self) -> Option<std::time::Instant> { self.0.get() }

    pub fn due(&self, now: std::time::Instant) -> bool {
        if self.next().is_none_or(|at| at > now) { return false; }
        self.0.set(None);
        true
    }

    pub fn pace(&self, now: std::time::Instant) {
        if self.next().is_some() { self.request(now + std::time::Duration::from_millis(16)); }
    }
}

#[cfg(test)]
#[path = "../test/presentation.rs"]
mod tests;
