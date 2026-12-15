use aster_gfx::damage::{Bounds, Damage, Frames};
use aster_gfx::render::DrawList;

pub fn submit<E>(frames: &mut Frames, list: &DrawList, size: (u32,u32), force: bool, draw: impl FnOnce(&[Bounds]) -> Result<bool, E>) -> Result<(), E> {
    let frame = frames.prepare(list, size, force);
    let dirty = match frame.damage() {
        Damage::Unchanged => return Ok(()),
        Damage::Full => &[][..],
        Damage::Partial(rects) => rects.as_slice(),
    };
    if draw(dirty)? { frame.presented(); }
    Ok(())
}

#[cfg(test)]
#[path = "../test/presentation.rs"]
mod tests;
