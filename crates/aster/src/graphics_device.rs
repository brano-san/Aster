pub(crate) fn current<D, E: std::fmt::Display>(
    slot: &mut Option<D>,
    software: bool,
    lost: impl Fn(&D) -> bool,
    create: impl Fn(bool) -> Result<D, E>,
) -> Result<&D, E> {
    forget_lost(slot, lost);
    if slot.is_none() {
        let device = create(software).or_else(|error| {
            if software { return Err(error); }
            tracing::warn!("hardware device: {error}");
            create(true)
        })?;
        *slot = Some(device);
    }
    Ok(slot.as_ref().expect("initialized graphics device"))
}

pub(crate) fn forget_lost<D>(slot: &mut Option<D>, lost: impl Fn(&D) -> bool) {
    if slot.as_ref().is_some_and(lost) {
        *slot = None;
    }
}

#[cfg(test)]
#[path = "../test/graphics_device.rs"]
mod tests;
