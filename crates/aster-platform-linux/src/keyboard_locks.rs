use std::ffi::{c_char, c_int, c_ulong, c_void};
use std::ptr::{null_mut, NonNull};
use std::sync::{mpsc, Arc};
use std::sync::atomic::{AtomicU8, Ordering};
use winit::event_loop::OwnedDisplayHandle;
use winit::raw_window_handle::{HasDisplayHandle, RawDisplayHandle};

pub(super) type Pointer = *mut c_void;

pub(super) fn load_library(name: &str) -> Option<libloading::Library> {
    use libloading::os::unix::{Library, RTLD_LOCAL, RTLD_NOW};
    unsafe { Library::open(Some(name), RTLD_LOCAL | RTLD_NOW) }.ok().map(Into::into)
}

const UNKNOWN: u8 = 1;

pub(crate) struct KeyboardLocks {
    requests: mpsc::SyncSender<()>,
    observed: Arc<AtomicU8>,
}

impl KeyboardLocks {
    pub(crate) fn start(display: OwnedDisplayHandle) -> Self {
        let (requests, updates) = mpsc::sync_channel(1);
        let observed = Arc::new(AtomicU8::new(UNKNOWN));
        let result = observed.clone();
        let _ = std::thread::Builder::new().name("aster-keyboard-locks".into()).spawn(move || {
            let Ok(handle) = display.display_handle() else { return };
            match handle.as_raw() {
                RawDisplayHandle::Xlib(_) | RawDisplayHandle::Xcb(_) => { x11(&updates, &result); }
                RawDisplayHandle::Wayland(raw) => { crate::wayland_locks::watch(raw.display.as_ptr(), &updates, result); }
                _ => {}
            }
        });
        Self { requests, observed }
    }

    pub(crate) fn refresh(&self) { let _ = self.requests.try_send(()); }

    pub(crate) fn take(&self, previous: u8) -> u8 {
        match self.observed.swap(UNKNOWN, Ordering::AcqRel) {
            UNKNOWN => previous,
            locks => locks,
        }
    }
}

fn x11(updates: &mpsc::Receiver<()>, result: &AtomicU8) -> Option<()> {
    let lib = load_library("libX11.so.6")?;
    let open = unsafe { lib.get::<unsafe extern "C" fn(*const c_char) -> Pointer>("XOpenDisplay") }.ok()?;
    let close = unsafe { lib.get::<unsafe extern "C" fn(Pointer) -> c_int>("XCloseDisplay") }.ok()?;
    let atom = unsafe { lib.get::<unsafe extern "C" fn(Pointer, *const c_char, c_int) -> c_ulong>("XInternAtom") }.ok()?;
    let indicator = unsafe { lib.get::<unsafe extern "C" fn(Pointer, c_ulong, *mut c_int, *mut c_int, Pointer, *mut c_int) -> c_int>("XkbGetNamedIndicator") }.ok()?;
    let display = NonNull::new(unsafe { open(std::ptr::null()) })?.as_ptr();
    let names = [c"Caps Lock", c"Num Lock"].map(|name| unsafe { atom(display, name.as_ptr(), 1) });
    loop {
        let mut bits = 0;
        let mut known = false;
        for (atom, mask) in names.into_iter().zip([64, 128]) {
            let mut active = 0;
            if atom != 0 && unsafe { indicator(display, atom, null_mut(), &mut active, null_mut(), null_mut()) } != 0 {
                known = true;
                if active != 0 { bits |= mask; }
            }
        }
        if known { result.store(bits, Ordering::Release); }
        if updates.recv().is_err() { break; }
    }
    unsafe { close(display); }
    Some(())
}

#[cfg(test)]
#[path = "../test/keyboard_locks.rs"]
mod tests;
