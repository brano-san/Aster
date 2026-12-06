use std::ffi::{c_char, c_int, c_ulong, c_void, CStr};
use std::ptr::{null_mut, NonNull};
use std::sync::{mpsc, Arc};
use std::sync::atomic::{AtomicU8, Ordering};
use winit::event_loop::OwnedDisplayHandle;
use winit::raw_window_handle::{HasDisplayHandle, RawDisplayHandle};

pub(super) type Pointer = *mut c_void;

pub(super) struct Library(NonNull<c_void>);

impl Library {
    pub(super) fn open(name: &CStr) -> Option<Self> {
        NonNull::new(unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_LOCAL | libc::RTLD_NOW) }).map(Self)
    }

    pub(super) fn address(&self, name: &CStr) -> Option<NonNull<c_void>> {
        NonNull::new(unsafe { libc::dlsym(self.0.as_ptr(), name.as_ptr()) })
    }
}

impl Drop for Library {
    fn drop(&mut self) { unsafe { libc::dlclose(self.0.as_ptr()); } }
}

macro_rules! symbol {
    ($lib:expr, $name:literal, $signature:ty) => {{
        let name = std::ffi::CStr::from_bytes_with_nul(concat!($name, "\0").as_bytes()).ok()?;
        unsafe { std::mem::transmute::<Pointer, $signature>($lib.address(name)?.as_ptr()) }
    }};
}
pub(super) use symbol;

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
                RawDisplayHandle::Wayland(raw) => { crate::wayland_locks::watch(raw.display.as_ptr(), &updates, &result); }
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
    let lib = Library::open(c"libX11.so.6")?;
    let open = symbol!(lib, "XOpenDisplay", unsafe extern "C" fn(*const c_char) -> Pointer);
    let close = symbol!(lib, "XCloseDisplay", unsafe extern "C" fn(Pointer) -> c_int);
    let atom = symbol!(lib, "XInternAtom", unsafe extern "C" fn(Pointer, *const c_char, c_int) -> c_ulong);
    let indicator = symbol!(lib, "XkbGetNamedIndicator", unsafe extern "C" fn(Pointer, c_ulong, *mut c_int, *mut c_int, Pointer, *mut c_int) -> c_int);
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
